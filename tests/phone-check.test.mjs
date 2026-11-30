// @ts-check
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { classifyShape, decide, landlineGeo, lookupDat, normalize, parseVcard } from '../bin/phone-check.mjs';

const cli = fileURLToPath(new URL('../bin/phone-check.mjs', import.meta.url));

// A synthetic phone.dat built the way the real one is laid out: header, records, then 9-byte index entries sorted by
// the 7-digit prefix as a uint32 (the real one's trap: the prefix is not ASCII).
/**
 * @param {[prefix: number, type: number, text: string][]} records
 * @returns {Buffer}
 */
function buildDat(records) {
  const header = Buffer.alloc(8);
  header.write('2502', 0, 'ascii');
  let recordRegion = Buffer.alloc(0);
  /** @type {Map<string, number>} */
  const offsets = new Map();
  for (const [, , text] of records) {
    if (offsets.has(text)) continue;
    offsets.set(text, 8 + recordRegion.length);
    recordRegion = Buffer.concat([recordRegion, Buffer.from(text, 'utf8'), Buffer.from([0])]);
  }
  const sorted = [...records].sort((a, b) => a[0] - b[0]);
  const index = Buffer.alloc(sorted.length * 9);
  sorted.forEach(([prefix, type, text], i) => {
    index.writeUInt32LE(prefix, i * 9);
    index.writeUInt32LE(offsets.get(text) ?? 0, i * 9 + 4);
    index.writeUInt8(type, i * 9 + 8);
  });
  const buf = Buffer.concat([header, recordRegion, index]);
  buf.writeUInt32LE(8 + recordRegion.length, 4);
  return buf;
}

const DAT = buildDat([
  [1380013, 1, '北京|北京|100000|010'],
  [1381111, 1, '上海|上海|200000|021'],
  [1381234, 1, '江苏|连云港|222000|0518'],
  [1382222, 2, '广东|深圳|518000|0755'],
  [1651234, 6, '北京|北京|100000|010'],
]);

test('normalize strips +86, 86, spacing, dashes and parentheses', () => {
  assert.equal(normalize('+86 138-0013-8000'), '13800138000');
  assert.equal(normalize('8613800138000'), '13800138000');
  assert.equal(normalize('008613800138000'), '13800138000');
  assert.equal(normalize('(020) 1234 5678'), '02012345678');
  assert.equal(normalize('0755-1234 5678'), '075512345678');
  assert.equal(normalize('\u202A+86 138-0013-8000\u202C'), '13800138000');
  assert.equal(normalize('\u2068(020) 1234 5678\u2069'), '02012345678');
  assert.equal(normalize('\u200E95338\u200F'), '95338');
});

test('classifyShape names each number shape', () => {
  assert.equal(classifyShape('13800138000'), 'mobile');
  assert.equal(classifyShape('02012345678'), 'landline');
  assert.equal(classifyShape('95338'), 'service95');
  assert.equal(classifyShape('950616'), 'service95');
  assert.equal(classifyShape('10109777'), 'service1010');
  assert.equal(classifyShape('4008507777'), 'service400');
  assert.equal(classifyShape('96110'), 'short');
  assert.equal(classifyShape('12345'), 'short');
  assert.equal(classifyShape('123456789012'), 'unknown');
  assert.equal(classifyShape(normalize('Mom')), 'unknown');
  assert.equal(classifyShape(normalize('张三')), 'unknown');
});

test('lookupDat binary-searches the uint32 index and maps the card type', () => {
  assert.equal(lookupDat(DAT, '13800138000')?.province, '北京');
  assert.equal(lookupDat(DAT, '13800138000')?.carrier, '移动');
  assert.equal(lookupDat(DAT, '13800138000')?.virtual, false);
  assert.equal(lookupDat(DAT, '13812345678')?.city, '连云港');
  assert.equal(lookupDat(DAT, '16512345678')?.carrier, '移动虚拟');
  assert.equal(lookupDat(DAT, '16512345678')?.virtual, true);
  assert.equal(lookupDat(DAT, '13899990000'), undefined, 'a prefix the dat does not hold');
  assert.equal(lookupDat(DAT, '1380013')?.province, '北京', 'a bare 7-digit prefix is a valid key');
  assert.equal(lookupDat(DAT, '138001'), undefined, 'shorter than 7 digits');
});

test('landlineGeo induces the area-code table from the records', () => {
  assert.equal(landlineGeo(DAT, '02112345678')?.city, '上海');
  assert.equal(landlineGeo(DAT, '02112345678')?.areaCode, '021');
  assert.equal(landlineGeo(DAT, '075512345678')?.city, '深圳');
  assert.equal(landlineGeo(DAT, '075512345678')?.areaCode, '0755');
  assert.equal(landlineGeo(DAT, '02912345678'), undefined, 'an area code the dat never mentions');
});

test('parseVcard reads organisation, numbers and url out of a vCards yaml', () => {
  const parsed = parseVcard(
    [
      'basic:',
      '  organization: 顺丰速运',
      '  cellPhone:',
      '    - 95338',
      '    - "400-811-1111"',
      '  workEmail:',
      '    - email: a@b.c',
      '      label: x',
      '  url: https://www.sf-express.com/chn/sc',
    ].join('\n'),
    '快递物流',
  );
  assert.deepEqual(parsed, { organization: '顺丰速运', category: '快递物流', url: 'https://www.sf-express.com/chn/sc', phones: ['95338', '4008111111'] });
  assert.equal(parseVcard('basic:\n  name: x\n', 'x'), undefined);
});

test('decide ranks 黄页, then crowd tags, then shape', () => {
  const courierYellow = { number: '95338', organization: '顺丰速运', category: '快递物流' };
  assert.equal(decide('95338', 'service95', undefined, courierYellow, undefined).label, '快递/外卖（平台官方号）');
  assert.equal(decide('95555', 'service95', undefined, { number: '95555', organization: '招商银行', category: '金融银行' }, undefined).label, '机构（金融银行：招商银行）');
  assert.equal(decide('13812345678', 'mobile', undefined, undefined, { tmini: { text: '快递送餐' } }).label, '快递/外卖（众包标记）');
  assert.equal(decide('02012345678', 'landline', undefined, undefined, { tencentText: '商业营销', tmini: { text: '广告推销' } }).label, '骚扰/营销');
  assert.match(decide('13812345678', 'mobile', undefined, undefined, { tmini: { text: '圆通快递' }, tencentCode: 4 }).label, /并存/);
  const virtual = decide('16512345678', 'mobile', { prefix: '1651234', province: '北京', city: '北京', zip: '100000', areaCode: '010', carrier: '移动虚拟', virtual: true }, undefined, { tencentCode: 0 });
  assert.equal(virtual.label, '普通手机号（无标记，可能是骑手/快递员本人或私人）');
  assert.ok(virtual.reasons.some((r) => /虚拟运营商/.test(r)));
  assert.equal(decide('123456789', 'unknown', undefined, undefined, undefined).label, '无法识别的号码形态');
});

/**
 * @param {string[]} args
 * @param {Record<string, string>} [env]
 */
function run(args, env = {}) {
  return spawnSync(process.execPath, [cli, ...args], { encoding: 'utf8', env: { ...process.env, ...env } });
}

test('the CLI answers offline from a cache dir it did not have to download into', () => {
  const cache = mkdtempSync(join(tmpdir(), 'phone-check-'));
  try {
    writeFileSync(join(cache, 'phone.dat'), DAT);
    writeFileSync(join(cache, 'vcards.json'), JSON.stringify([
      { number: '95338', organization: '顺丰速运', category: '快递物流', url: 'https://www.sf-express.com/chn/sc' },
      { number: '057188808880', organization: '浙里办', category: '政府机构', url: 'https://www.zjzwfw.gov.cn/' },
    ]));
    const result = run(['+86 138-0013-8000', '16512345678', '13899990000', '95338', '021-12345678', '0571-8880-8880', '--json'], { PHONE_CHECK_CACHE: cache });
    assert.equal(result.status, 0, result.stderr);
    const out = JSON.parse(result.stdout);
    assert.equal(out.datVersion, '2502');
    assert.equal(out.online, false);
    const [mobile, virtual, unknown, courier, landline, gov] = out.results;
    assert.equal(mobile.geo.province, '北京');
    assert.equal(mobile.geo.carrier, '移动');
    assert.equal(virtual.geo.virtual, true);
    assert.match(virtual.verdict.label, /普通手机号/);
    assert.equal(unknown.geo, undefined);
    assert.equal(courier.yellow.organization, '顺丰速运');
    assert.equal(courier.verdict.label, '快递/外卖（平台官方号）');
    assert.equal(landline.geo.city, '上海');
    assert.equal(landline.geo.areaCode, '021');
    assert.equal(gov.number, '057188808880');
    assert.equal(gov.verdict.label, '机构（政府机构：浙里办）');
  } finally {
    rmSync(cache, { recursive: true, force: true });
  }
});

test('the CLI prints a readable report and refuses bad usage', () => {
  const cache = mkdtempSync(join(tmpdir(), 'phone-check-'));
  try {
    writeFileSync(join(cache, 'phone.dat'), DAT);
    writeFileSync(join(cache, 'vcards.json'), '[]');
    const report = run(['95338'], { PHONE_CHECK_CACHE: cache });
    assert.equal(report.status, 0, report.stderr);
    assert.match(report.stdout, /phone\.dat 2502 · 黄页 0 条 · 离线/);
    assert.match(report.stdout, /95338 {2}\[service95\]/);
    assert.match(report.stdout, /⇒ 企业 95xxx 客服号（非黄页）/);
    assert.equal(run([], { PHONE_CHECK_CACHE: cache }).status, 2);
    assert.equal(run(['--bogus'], { PHONE_CHECK_CACHE: cache }).status, 2);
    assert.equal(run(['--help']).status, 0);
  } finally {
    rmSync(cache, { recursive: true, force: true });
  }
});

test('the CLI runs when invoked through a symlink, the way npm and npx install its bin', () => {
  const cache = mkdtempSync(join(tmpdir(), 'phone-check-link-'));
  try {
    writeFileSync(join(cache, 'phone.dat'), DAT);
    writeFileSync(join(cache, 'vcards.json'), '[]');
    // node_modules/.bin/phone-check → ../phone-check/bin/phone-check.mjs: argv[1] is the link, import.meta.url is not
    const link = join(cache, 'phone-check');
    symlinkSync(cli, link);
    const result = spawnSync(process.execPath, [link, '95338'], { encoding: 'utf8', env: { ...process.env, PHONE_CHECK_CACHE: cache } });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /95338 {2}\[service95\]/, 'a bare import that never ran main would print nothing');
  } finally {
    rmSync(cache, { recursive: true, force: true });
  }
});

test('the CLI exits 1 with the failing download named when the cache is empty and the download fails', () => {
  const empty = mkdtempSync(join(tmpdir(), 'phone-check-empty-'));
  try {
    // port 9 (discard) refuses connections at once; no external network is touched
    const result = run(['95338'], { PHONE_CHECK_CACHE: empty, PHONE_CHECK_DAT_URL: 'http://127.0.0.1:9/phone.dat' });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /phone\.dat download failed/);
    assert.equal(result.stdout, '');
  } finally {
    rmSync(empty, { recursive: true, force: true });
  }
});
