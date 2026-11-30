# phone-check

给一个中国手机号或固话，回答四个问题：**归属地/运营商？是快递/外卖？是骚扰/营销？是机构？**

```
$ npx --yes github:happyjake/phone-check 95338 10109777 020-3957-5218 16512345678 --online
phone.dat 2502 · 黄页 455 条 · 在线已查

95338  [service95]
  黄页: 快递物流 / 顺丰速运 https://www.sf-express.com/chn/sc
  腾讯: 机构电话
  tmini: 顺丰速运
  ⇒ 快递/外卖（平台官方号）
     - 黄页命中 快递物流/顺丰速运

10109777  [service1010]
  黄页: 外卖订餐 / 美团外卖 https://waimai.meituan.com/
  ⇒ 快递/外卖（平台官方号）

02039575218  [landline]
  归属地: 广东 广州  固话  区号 020  邮编 510000
  腾讯: 商业营销
  tmini: 广告推销
  ⇒ 骚扰/营销
     - 众包标记 商业营销/广告推销

16512345678  [mobile]
  归属地: 北京 北京  移动虚拟（虚拟运营商）  区号 010  邮编 100000
  腾讯: 无标记
  tmini: 骚扰电话  北京 北京 移动虚拟运营商
  ⇒ 骚扰/营销
     - 众包标记 骚扰电话
```

零依赖，单文件；Node ≥ 20。

## 运行

```sh
npx --yes github:happyjake/phone-check <号码>... [--online] [--json] [--refresh]
# 或
npm install -g happyjake/phone-check && phone-check <号码>...
# 或
git clone https://github.com/happyjake/phone-check && node phone-check/bin/phone-check.mts <号码>...
```

| 选项 | 作用 |
|---|---|
| `--online` | 再查众包标记（腾讯手机管家、360、tmini），每个号码 3 个请求 |
| `--json` | 机器可读输出 |
| `--refresh` | 重新下载 phone.dat 和黄页 |
| `--help` | 用法 |

号码怎么写都行：`+86 138-0013-8000`、`(020) 3957 5218`、`0755-12345678`。

环境变量：`PHONE_CHECK_CACHE`（缓存目录，默认 `~/.cache/phone-check`，放 `phone.dat` 和 `vcards.json`）、`PHONE_CHECK_DAT_URL`（换一个 phone.dat 下载地址，比如镜像或固定版本）。

退出码：0 已作答，1 下载失败，2 用法错误。离线查不到的号码不会报错——判定里会写明「无标记」。

## 怎么判断

三层证据，可靠性从高到低：

1. **号码形态 + 离线归属地**：`phone.dat`（[pangongzi/phone](https://github.com/pangongzi/phone)，2025.02 版，51.7 万号段）按前 7 位给出省、市、邮编、区号、运营商，含虚拟运营商。毫秒级，不联网。
2. **离线黄页**：[metowolf/vCards](https://github.com/metowolf/vCards) 的 321 个机构/企业官方号，分类含「快递物流」「外卖订餐」「政府机构」「金融银行」等。
3. **在线众包标记**（`--online`）：腾讯手机管家的官方查询接口（粗分类：机构/广告营销/商业营销/商户认证）、360 归属地、tmini 聚合标签（细标签：快递送餐、圆通快递、房产中介、骚扰电话…）。详见 [docs/data-sources.md](docs/data-sources.md)。

判定顺序：黄页命中 → 快递/外卖或机构；否则看众包标签（快递类且无骚扰类 → 快递/外卖；有骚扰类 → 骚扰/营销）；否则按号码形态给结论（95xxx/1010xxxx/400 企业号、短号、普通手机号、固话）。

## 局限

- **骑手/快递员打给你的通常是隐私号或他本人的手机号，不是顺丰 95338 这种官方号。** 这类号码只有众包标记能认出来，而且经常认不出来。
- 虚拟运营商号段（170/171/162/165/167…）多半是隐私号，但外卖、快递、网约车、房产中介、电销都在用，脚本只会提示，不会定性。
- 携号转网后运营商字段不可信；归属地按号段算，仍然可靠。
- 众包标记数据在 360/腾讯/百度/电话邦/泰迪熊等平台手里，都没有正式开放的 API；这里用的是它们申诉页背后的查询接口和一个第三方聚合代理，随时可能变。
- 黄页只覆盖官方号，而且是 vCards 的 321 个条目，不多。

## 数据更新

`phone.dat` 和黄页在首次运行时下载并缓存；`--refresh` 重新拉取。数据版本显示在输出首行（`phone.dat 2502` = 2025 年 2 月）。

## 开发

```sh
npm install     # 开发依赖只有 typescript 和 @types/node
npm test        # tsc --checkJs 类型检查 + node --test（合成 phone.dat 夹具，不联网）
```

源码是带 JSDoc 类型、`// @ts-check` 的纯 JavaScript，不是 `.mts`：npm 把包装进 `node_modules` 后 Node 拒绝做类型擦除（`ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING`），`.mts` 的 bin 一装就不能跑。

MIT
