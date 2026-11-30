#!/usr/bin/env node
// phone-check: what is this Chinese phone number? 归属地 / 快递外卖 / 骚扰营销 / 机构.
//
// Three layers of evidence, most to least reliable:
//   1. shape + offline 归属地   phone.dat (pangongzi/phone, 2025.02, 517k prefixes): first 7 digits → province, city,
//                               zip, area code, carrier (incl. virtual operators, a privacy-number hint).
//   2. offline 黄页             metowolf/vCards (321 organisations, categories 快递物流 / 外卖订餐 / 政府机构 …):
//                               the official numbers of couriers, delivery platforms, banks, government hotlines.
//   3. online crowd tags        --online: Tencent 手机管家 (first-party JSONP, no key; coarse category), 360 归属地,
//                               and tmini PhoneInfo (a third-party aggregator with fine tags such as 快递送餐 /
//                               房产中介 / 骚扰电话; no SLA).
//
// The number's shape is itself evidence: 95xxx / 1010xxxx / 400-800 are enterprise service numbers; 170/171/162/165/167
// are virtual operators, i.e. usually privacy numbers that delivery, ride-hailing and telemarketing all share.
// A courier calling you is normally on a privacy number or his own mobile, never on 95338 — so for those only the
// crowd tags can tell, and they often cannot.
//
//   phone-check <number>... [--online] [--json] [--refresh] [--help]
//     --online   also query the crowd-tag sources (network; three requests per number)
//     --json     machine-readable output
//     --refresh  re-download phone.dat and the 黄页 before answering
//
// Numbers may be written any way: +86 138-0013-8000, (020) 1234 5678, 0755-12345678.
//
// Env: PHONE_CHECK_CACHE    cache directory, default ~/.cache/phone-check (phone.dat, vcards.json)
//      PHONE_CHECK_DAT_URL  another phone.dat to download (a mirror, a pinned version), default pangongzi/phone on GitHub
// Exit: 0 answered, 1 a download failed, 2 usage. Offline lookups never fail on an unknown number: the verdict says so.
// Needs Node ≥ 20; no dependencies, no build step. Plain JavaScript with JSDoc types (checked by `tsc --checkJs` in
// the test script): a .mts bin cannot run once npm installs it — Node refuses to strip types inside node_modules.
//
// @ts-check

import { realpathSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { pathToFileURL } from "node:url";
import { join } from "node:path";

/**
 * @typedef {"mobile" | "landline" | "service95" | "service1010" | "service400" | "short" | "unknown"} Shape
 * @typedef {{ prefix: string, province: string, city: string, zip: string, areaCode: string, carrier: string, virtual: boolean }} GeoInfo
 * @typedef {{ number: string, organization: string, category: string, url?: string }} YellowEntry
 * @typedef {{ tencentCode?: number, tencentText?: string, tencentNote?: string, area360?: { province: string, city: string, sp: string }, tmini?: { text: string, province?: string, city?: string, cardType?: string } }} Online
 * @typedef {{ label: string, reasons: string[] }} Verdict
 * @typedef {{ number: string, shape: Shape, geo?: GeoInfo, yellow?: YellowEntry, online?: Online, verdict: Verdict }} Result
 * @typedef {{ organization: string, category: string, url?: string, phones: string[] }} ParsedVcard
 */

const DAT_URL = "https://raw.githubusercontent.com/pangongzi/phone/master/src/data/phone.dat";
const VCARDS_TREE_URL = "https://api.github.com/repos/metowolf/vCards/git/trees/master?recursive=1";
const VCARDS_RAW = "https://raw.githubusercontent.com/metowolf/vCards/master/";
const TENCENT_REFERER = "https://yun.m.qq.com/shouguan/audit/";
const UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36";

/** @type {Record<number, string>} */
const CARRIER = { 1: "移动", 2: "联通", 3: "电信", 4: "电信虚拟", 5: "联通虚拟", 6: "移动虚拟", 7: "广电", 8: "广电虚拟" };
/** @type {Record<number, string>} */
const TENCENT_CODE = { 0: "无标记", 1: "机构电话", 2: "广告营销", 4: "商业营销", 5: "商户认证" };

// ---------- number normalisation and shape ----------
/** @param {string} raw */
export function normalize(raw) {
  let s = raw.trim().replace(/[\s\p{Cf}\-()（）]/gu, "");
  if (s.startsWith("+86")) s = s.slice(3);
  else if (s.startsWith("0086")) s = s.slice(4);
  else if (s.startsWith("86") && s.length === 13) s = s.slice(2);
  return s;
}

/** @param {string} n @returns {Shape} */
export function classifyShape(n) {
  if (/^1[3-9]\d{9}$/.test(n)) return "mobile";
  if (/^0\d{9,11}$/.test(n)) return "landline";
  if (/^95\d{3,4}$/.test(n)) return "service95";
  if (/^1010\d{4}$/.test(n)) return "service1010";
  if (/^[48]00\d{7}$/.test(n)) return "service400";
  if (/^\d{3,6}$/.test(n)) return "short";
  return "unknown";
}

// ---------- offline 归属地: phone.dat ----------
// Header 8 bytes: version (4 ASCII, 2502 = 2025-02) + offset of the first index entry (uint32 LE). Index entries run to
// EOF, 9 bytes each, sorted: prefix as uint32 LE (NOT 7 ASCII digits), record offset uint32 LE, card type uint8.
// Record: "<省>|<市>|<邮编>|<区号>\0".

/** @param {Buffer} buf */
export function datVersion(buf) { return buf.subarray(0, 4).toString("ascii"); }

/**
 * @param {Buffer} buf
 * @param {number} offset
 * @returns {string[]}
 */
function readRecord(buf, offset) {
  let end = offset; while (end < buf.length && buf[end] !== 0) end++;
  return buf.subarray(offset, end).toString("utf8").split("|");
}

/**
 * @param {Buffer} buf
 * @param {string} digits
 * @returns {GeoInfo | undefined}
 */
export function lookupDat(buf, digits) {
  const prefix = digits.slice(0, 7);
  if (!/^\d{7}$/.test(prefix)) return undefined;
  const key = Number(prefix);
  const indexStart = buf.readUInt32LE(4);
  const count = Math.floor((buf.length - indexStart) / 9);
  let lo = 0, hi = count - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const at = indexStart + mid * 9;
    const k = buf.readUInt32LE(at);
    if (k === key) {
      const [province = "", city = "", zip = "", areaCode = ""] = readRecord(buf, buf.readUInt32LE(at + 4));
      const carrier = CARRIER[buf.readUInt8(at + 8)] ?? "未知";
      return { prefix, province, city, zip, areaCode, carrier, virtual: carrier.includes("虚拟") };
    }
    if (k < key) lo = mid + 1; else hi = mid - 1;
  }
  return undefined;
}

/** @type {Map<string, { province: string, city: string, zip: string }> | undefined} */
let areaCodeMap;

/**
 * Landline area code → province/city, induced from the dat's own records (every prefix record carries its area code).
 * @param {Buffer} buf
 * @param {string} n
 * @returns {GeoInfo | undefined}
 */
export function landlineGeo(buf, n) {
  areaCodeMap ??= (() => {
    /** @type {Map<string, { province: string, city: string, zip: string }>} */
    const map = new Map();
    const indexStart = buf.readUInt32LE(4);
    const count = Math.floor((buf.length - indexStart) / 9);
    const seen = new Set();
    for (let i = 0; i < count; i++) {
      const recordOffset = buf.readUInt32LE(indexStart + i * 9 + 4);
      if (seen.has(recordOffset)) continue;
      seen.add(recordOffset);
      const [province = "", city = "", zip = "", areaCode = ""] = readRecord(buf, recordOffset);
      if (areaCode && !map.has(areaCode)) map.set(areaCode, { province, city, zip });
    }
    return map;
  })();
  const a3 = n.slice(0, 3), a4 = n.slice(0, 4);
  const hit = areaCodeMap.get(a3) ?? areaCodeMap.get(a4);
  if (!hit) return undefined;
  const areaCode = areaCodeMap.has(a3) ? a3 : a4;
  return { prefix: n.slice(0, areaCode.length), province: hit.province, city: hit.city, zip: hit.zip, areaCode, carrier: "固话", virtual: false };
}

// ---------- offline 黄页: metowolf/vCards ----------
// One vCard is a small fixed YAML: basic.organization, basic.cellPhone (a list of "- number" lines), basic.url.

/**
 * @param {string} text
 * @param {string} category
 * @returns {ParsedVcard | undefined}
 */
export function parseVcard(text, category) {
  const organization = /^ {2}organization:\s*(.+)$/m.exec(text)?.[1]?.trim().replace(/^["']|["']$/g, "");
  if (!organization) return undefined;
  const url = /^ {2}url:\s*(\S+)$/m.exec(text)?.[1];
  const phones = [];
  const list = /^ {2}cellPhone:\s*\n((?: {4}- .*(?:\n|$))+)/m.exec(text)?.[1];
  if (list) for (const line of list.trimEnd().split("\n")) {
    const value = normalize(line.replace(/^ {4}- /, "").trim().replace(/^["']|["']$/g, ""));
    if (value) phones.push(value);
  }
  return { organization, category, ...(url ? { url } : {}), phones };
}

/**
 * @param {YellowEntry[]} entries
 * @param {string} n
 * @returns {YellowEntry | undefined}
 */
export function lookupYellow(entries, n) {
  return entries.find((e) => e.number === n);
}

/**
 * @param {string} url
 * @param {string} what
 * @param {RequestInit} init
 * @returns {Promise<Response>}
 */
async function download(url, what, init) {
  let res;
  try { res = await fetch(url, init); }
  catch (error) {
    const cause = /** @type {{ cause?: { message?: string } }} */ (error)?.cause?.message;
    throw new Error(`${what} download failed: ${cause ?? /** @type {Error} */ (error).message} (${url})`);
  }
  if (!res.ok) throw new Error(`${what} download failed: HTTP ${res.status} (${url})`);
  return res;
}

/**
 * @param {string} cacheDir
 * @param {boolean} refresh
 * @returns {Promise<Buffer>}
 */
async function ensureDat(cacheDir, refresh) {
  const path = join(cacheDir, "phone.dat");
  if (!refresh) { try { return await readFile(path); } catch { /* not cached yet */ } }
  const res = await download(process.env.PHONE_CHECK_DAT_URL || DAT_URL, "phone.dat", { signal: AbortSignal.timeout(120_000) });
  const buf = Buffer.from(await res.arrayBuffer());
  if (buf.length < 8 || !/^\d{4}$/.test(datVersion(buf))) throw new Error(`phone.dat download is not a phone.dat (${buf.length} bytes)`);
  await mkdir(cacheDir, { recursive: true });
  await writeFile(path, buf);
  return buf;
}

/**
 * @param {string} cacheDir
 * @param {boolean} refresh
 * @returns {Promise<YellowEntry[]>}
 */
async function ensureYellow(cacheDir, refresh) {
  const path = join(cacheDir, "vcards.json");
  if (!refresh) { try { return JSON.parse(await readFile(path, "utf8")); } catch { /* not cached yet */ } }
  const treeRes = await download(VCARDS_TREE_URL, "vCards tree", { headers: { "User-Agent": UA }, signal: AbortSignal.timeout(20_000) });
  const tree = /** @type {{ tree: { path: string }[] }} */ (await treeRes.json());
  const paths = tree.tree.map((t) => t.path).filter((p) => /^data\/.+\.yaml$/.test(p));
  /** @type {YellowEntry[]} */
  const entries = [];
  await Promise.all(paths.map(async (p) => {
    const category = p.split("/")[1];
    const res = await fetch(VCARDS_RAW + encodeURI(p), { signal: AbortSignal.timeout(20_000) });
    if (!res.ok) return;
    const parsed = parseVcard(await res.text(), category);
    if (!parsed) return;
    for (const number of parsed.phones) entries.push({ number, organization: parsed.organization, category, ...(parsed.url ? { url: parsed.url } : {}) });
  }));
  if (!entries.length) throw new Error("vCards download produced no entries");
  await mkdir(cacheDir, { recursive: true });
  await writeFile(path, JSON.stringify(entries));
  return entries;
}

// ---------- online crowd tags ----------
/**
 * @param {string} url
 * @param {string} [referer]
 * @returns {Promise<string | undefined>}
 */
async function get(url, referer) {
  try {
    const res = await fetch(url, { headers: { "User-Agent": UA, ...(referer ? { Referer: referer } : {}) }, signal: AbortSignal.timeout(6000) });
    return res.ok ? await res.text() : undefined;
  } catch { return undefined; }
}

/**
 * @param {string | undefined} text
 * @returns {Record<string, unknown> | undefined}
 */
function jsonp(text) {
  if (!text) return undefined;
  const body = /^[^(]*\((.*)\)\s*;?\s*$/s.exec(text)?.[1] ?? text;
  try { return JSON.parse(body); } catch { return undefined; }
}

/**
 * @param {string} n
 * @param {Shape} shape
 * @returns {Promise<Online>}
 */
export async function lookupOnline(n, shape) {
  const out = {};
  const tencentable = shape === "mobile" || shape === "service95" || shape === "service1010" || shape === "short";
  const [txMobile, txLandline, area360, tmini] = await Promise.all([
    tencentable ? get(`https://yun.m.qq.com/core/sjg/moblie_phone_type?phone=${n}&callback=cb`, TENCENT_REFERER) : undefined,
    shape === "landline" ? get(`https://yun.m.qq.com/core/sjg/phone_type_uncode?phone=${n}&callback=cb`, TENCENT_REFERER) : undefined,
    get(`https://cx.shouji.360.cn/phonearea.php?number=${n}`),
    get(`https://tmini.net/api/PhoneInfo?phone=${n}`),
  ]);
  const t1 = jsonp(txMobile);
  if (t1 && typeof t1.data === "number") { out.tencentCode = t1.data; out.tencentNote = TENCENT_CODE[t1.data] ?? "未知代码"; }
  const t2 = jsonp(txLandline);
  if (t2 && t2.reCode === 0 && typeof t2.data === "string") out.tencentText = t2.data;
  try { const d = JSON.parse(area360 ?? "").data; if (d && typeof d.province === "string" && (d.province || d.sp)) out.area360 = d; } catch { /* not json */ }
  try { const d = JSON.parse(tmini ?? "").data; if (d && typeof d.Text === "string") out.tmini = { text: d.Text.trim(), province: d.Province, city: d.City, cardType: d.CardType }; } catch { /* not json */ }
  return out;
}

// ---------- verdict ----------
const TAG_COURIER = /快递|外卖|送餐|闪送|跑腿|骑手|配送|速递|物流/;
const TAG_HARASS = /骚扰|诈骗|推销|营销|广告|中介|贷款|催收|保险|理财|招聘|猎头|房产|培训|作弊|违法/;

/**
 * @param {string} n
 * @param {Shape} shape
 * @param {GeoInfo | undefined} geo
 * @param {YellowEntry | undefined} yellow
 * @param {Online | undefined} on
 * @returns {Verdict}
 */
export function decide(n, shape, geo, yellow, on) {
  const reasons = [];
  const tags = [];
  if (on?.tencentText) tags.push(on.tencentText);
  if (on?.tmini?.text) tags.push(on.tmini.text);
  if (on?.tencentCode === 2 || on?.tencentCode === 4) tags.push("营销");
  if (on?.tencentCode === 1) tags.push("机构");

  if (yellow) {
    reasons.push(`黄页命中 ${yellow.category}/${yellow.organization}`);
    if (/快递|外卖/.test(yellow.category)) return { label: "快递/外卖（平台官方号）", reasons };
    return { label: `机构（${yellow.category}：${yellow.organization}）`, reasons };
  }
  const courier = tags.filter((t) => TAG_COURIER.test(t));
  const harass = tags.filter((t) => TAG_HARASS.test(t));
  if (courier.length) reasons.push(`众包标记 ${courier.join("/")}`);
  if (harass.length) reasons.push(`众包标记 ${harass.join("/")}`);
  if (courier.length && !harass.length) return { label: "快递/外卖（众包标记）", reasons };
  if (harass.length) return { label: courier.length ? "骚扰/营销（与快递标记并存）" : "骚扰/营销", reasons };
  if (tags.includes("机构") || tags.includes("商户认证")) return { label: `机构（腾讯：${on?.tencentNote}）`, reasons };

  switch (shape) {
    case "service95": return { label: "企业 95xxx 客服号（非黄页）", reasons: ["95xxx 为工信部核配的全国统一客服号段"] };
    case "service1010": return { label: "企业 1010xxxx 总机号（非黄页）", reasons };
    case "service400": return { label: "企业 400/800 号（非黄页）", reasons };
    case "short": return { label: "短号/政务热线（非黄页）", reasons };
    case "mobile":
      if (geo?.virtual) reasons.push("虚拟运营商号段 → 常为隐私号（外卖/快递/网约车/中介外呼共用），不足以单独定性");
      if (on?.tencentCode === 0) reasons.push("腾讯：无标记");
      return { label: "普通手机号（无标记，可能是骑手/快递员本人或私人）", reasons };
    case "landline":
      return { label: "固话（无标记）", reasons: geo ? [] : ["未知区号"] };
    default:
      return { label: "无法识别的号码形态", reasons };
  }
}

// ---------- CLI ----------
const HELP = `phone-check <number>... [--online] [--json] [--refresh]
  归属地/运营商（离线 phone.dat）+ 黄页（metowolf/vCards）+ 众包标记（--online）→ 快递外卖 / 骚扰营销 / 机构
  --online    also query Tencent 手机管家, 360 and tmini (network)
  --json      machine-readable output
  --refresh   re-download phone.dat and the 黄页
Env: PHONE_CHECK_CACHE    cache dir, default ~/.cache/phone-check
      PHONE_CHECK_DAT_URL  another phone.dat to download, default pangongzi/phone on GitHub`;

/** @param {Result} r */
function print(r) {
  console.log(`\n${r.number}  [${r.shape}]`);
  if (r.geo) console.log(`  归属地: ${r.geo.province} ${r.geo.city}  ${r.geo.carrier}${r.geo.virtual ? "（虚拟运营商）" : ""}  区号 ${r.geo.areaCode}  邮编 ${r.geo.zip}`);
  else if (r.online?.area360) console.log(`  归属地(360): ${r.online.area360.province} ${r.online.area360.city} ${r.online.area360.sp}`);
  if (r.yellow) console.log(`  黄页: ${r.yellow.category} / ${r.yellow.organization}${r.yellow.url ? " " + r.yellow.url : ""}`);
  if (r.online) {
    if (r.online.tencentNote || r.online.tencentText) console.log(`  腾讯: ${[r.online.tencentNote, r.online.tencentText].filter(Boolean).join(" / ")}`);
    if (r.online.tmini) console.log(`  tmini: ${r.online.tmini.text || "(无标签)"}  ${r.online.tmini.province ?? ""} ${r.online.tmini.city ?? ""} ${r.online.tmini.cardType ?? ""}`);
  }
  console.log(`  ⇒ ${r.verdict.label}`);
  for (const reason of r.verdict.reasons) console.log(`     - ${reason}`);
}

/**
 * @param {string[]} argv
 * @returns {Promise<number>}
 */
export async function main(argv) {
  const flags = new Set(argv.filter((a) => a.startsWith("--")));
  const numbers = argv.filter((a) => !a.startsWith("--")).map(normalize).filter(Boolean);
  if (flags.has("--help") || flags.has("-h")) { console.log(HELP); return 0; }
  if (!numbers.length || [...flags].some((f) => !["--online", "--json", "--refresh"].includes(f))) { console.error(HELP); return 2; }
  const cacheDir = process.env.PHONE_CHECK_CACHE || join(homedir(), ".cache", "phone-check");
  const refresh = flags.has("--refresh");
  let dat, yellow;
  try {
    // Complete phone.dat first so a local DAT failure cannot start unrelated vCards requests.
    dat = await ensureDat(cacheDir, refresh);
    yellow = await ensureYellow(cacheDir, refresh);
  } catch (error) { console.error(`phone-check: ${/** @type {Error} */ (error).message}`); return 1; }

  /** @type {Result[]} */
  const results = [];
  for (const number of numbers) {
    const shape = classifyShape(number);
    const geo = shape === "mobile" ? lookupDat(dat, number) : shape === "landline" ? landlineGeo(dat, number) : undefined;
    const y = lookupYellow(yellow, number);
    const online = flags.has("--online") ? await lookupOnline(number, shape) : undefined;
    results.push({ number, shape, ...(geo ? { geo } : {}), ...(y ? { yellow: y } : {}), ...(online ? { online } : {}), verdict: decide(number, shape, geo, y, online) });
  }
  if (flags.has("--json")) { console.log(JSON.stringify({ datVersion: datVersion(dat), yellowCount: yellow.length, online: flags.has("--online"), results }, null, 2)); return 0; }
  console.log(`phone.dat ${datVersion(dat)} · 黄页 ${yellow.length} 条${flags.has("--online") ? " · 在线已查" : " · 离线（加 --online 查众包标记）"}`);
  for (const r of results) print(r);
  return 0;
}

// Run only when executed, not imported. npm and npx invoke the bin through a symlink (node_modules/.bin/phone-check
// → ../phone-check/bin/phone-check.mjs): process.argv[1] is that symlink while import.meta.url is the real file, so
// compare real paths or every npx run exits silently with 0 (it did, until a test invoked it through a symlink).
let invokedPath;
try { invokedPath = process.argv[1] ? realpathSync(process.argv[1]) : undefined; } catch { /* argv[1] is not a file on disk */ }
if (invokedPath && pathToFileURL(invokedPath).href === import.meta.url) {
  main(process.argv.slice(2)).then((code) => process.exit(code), (error) => { console.error(`phone-check: ${error?.message ?? error}`); process.exit(1); });
}
