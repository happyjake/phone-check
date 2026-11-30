# phone-check

给一个中国手机号或固话，回答四个问题：**归属地/运营商？是快递/外卖？是骚扰/营销？是机构？**

Rust 是主要实现；原 Node CLI 保留为行为参考和兼容入口。Rust 同时提供纯库、CLI 和供 iPhone/Swift 使用的 C FFI。

```console
$ cargo run --release -- 95338 10109777 020-1234-5678 16512345678
phone.dat 2502 · 黄页 455 条 · 离线（加 --online 查众包标记）

95338  [service95]
  黄页: 快递物流 / 顺丰速运 https://www.sf-express.com/chn/sc
  ⇒ 快递/外卖（平台官方号）
     - 黄页命中 快递物流/顺丰速运

10109777  [service1010]
  黄页: 外卖订餐 / 美团外卖 https://waimai.meituan.com/
  ⇒ 快递/外卖（平台官方号）
     - 黄页命中 外卖订餐/美团外卖

02012345678  [landline]
  归属地: 广东 广州  固话  区号 020  邮编 510000
  ⇒ 固话（无标记）

16512345678  [mobile]
  归属地: 北京 北京  移动虚拟（虚拟运营商）  区号 010  邮编 100000
  ⇒ 普通手机号（无标记，可能是骑手/快递员本人或私人）
     - 虚拟运营商号段 → 常为隐私号（外卖/快递/网约车/中介外呼共用），不足以单独定性
```

## 构建与运行

需要 stable Rust（最低 1.74）。

```sh
cargo build --release
./target/release/phone-check <号码>... [--online] [--json] [--refresh]
# 开发时也可
cargo run -- <号码>... [--online] [--json] [--refresh]
```

| 选项 | 作用 |
|---|---|
| `--online` | 再查众包标记（腾讯手机管家、360、tmini），每个号码最多 3 个请求 |
| `--json` | 机器可读输出；字段名和 Node 版一致，缺省可选字段不输出 |
| `--refresh` | 重新下载 phone.dat 和黄页 |
| `--help` / `-h` | 用法 |

号码怎么写都行：`+86 138-0013-8000`、`(020) 1234 5678`、`0755-12345678`。

环境变量：`PHONE_CHECK_CACHE`（缓存目录，默认 `~/.cache/phone-check`，放 `phone.dat` 和 `vcards.json`）、`PHONE_CHECK_DAT_URL`（换一个 phone.dat 下载地址，比如镜像或固定版本）。

退出码：0 已作答，1 下载或缓存错误，2 用法错误。离线查不到的号码不会报错——判定里会写明「无标记」。

### Node 兼容入口

```sh
npx --yes github:happyjake/phone-check <号码>... [--online] [--json] [--refresh]
# 或在仓库中
node bin/phone-check.mjs <号码>... [--online] [--json] [--refresh]
```

## 怎么判断

三层证据，可靠性从高到低：

1. **号码形态 + 离线归属地**：`phone.dat`（[pangongzi/phone](https://github.com/pangongzi/phone)，2025.02 版，51.7 万号段）按前 7 位给出省、市、邮编、区号、运营商，含虚拟运营商。纯内存二分查询，不联网。
2. **离线黄页**：[metowolf/vCards](https://github.com/metowolf/vCards) 的机构/企业官方号，分类含「快递物流」「外卖订餐」「政府机构」「金融银行」等。
3. **在线众包标记**（仅显式 `--online`）：腾讯手机管家的查询接口（粗分类）、360 归属地、tmini 聚合标签。详见 [docs/data-sources.md](docs/data-sources.md)。

判定顺序：黄页命中 → 快递/外卖或机构；否则看众包标签（快递类且无骚扰类 → 快递/外卖；有骚扰类 → 骚扰/营销）；否则按号码形态给结论（95xxx/1010xxxx/400 企业号、短号、普通手机号、固话）。

## Rust 库与 iPhone FFI

```rust
use phone_check::PhoneChecker;

let checker = PhoneChecker::from_cache_dir("cache")?;
let result = checker.lookup("+86 138-0013-8000"); // 完全离线，不执行网络 I/O
println!("{}", result.verdict.label);
# Ok::<(), phone_check::PhoneCheckError>(())
```

`PhoneChecker` 不可变且 `Send + Sync`，可跨线程共享。`lookup_online(raw, timeout)` 才会访问网络，四个源并发请求，单源失败不会让整个查询失败。

iOS 使用 `staticlib` + 手写 C 头文件，不引入 UniFFI 代码生成层：

```sh
rustup target add aarch64-apple-ios
cargo build --release --target aarch64-apple-ios
# target/aarch64-apple-ios/release/libphone_check.a + include/phone_check.h
```

ES100 Context App 的函数名、JSON envelope、内存所有权、Swift 调用示例和通知集成边界见 **[docs/ios.md](docs/ios.md)**。通知和 Swift App 代码不在本仓库实现。

## 数据更新

`phone.dat` 和黄页在 CLI 首次运行时下载并缓存；`--refresh` 重新拉取。数据版本显示在输出首行（`phone.dat 2502` = 2025 年 2 月）。Rust 库和 FFI 构造函数只读取调用者提供的数据，绝不会自行补缓存或联网。

## 局限

- **骑手/快递员打给你的通常是隐私号或他本人的手机号，不是官方客服号。** 这类号码只有众包标记可能认出来，而且经常认不出来。
- 虚拟运营商号段（170/171/162/165/167…）常用于隐私号，但外卖、快递、网约车、中介、电销都在用，工具只提示，不单独定性。
- 携号转网后运营商字段不可信；归属地按号段计算。
- 众包标记接口不是有 SLA 的正式开放 API，可能变动或不可用。
- 黄页只覆盖数据集中的机构官方号。

## 开发

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test

npm install
npm test                 # Node 参考实现的类型检查与测试
```

Rust 单测和 CLI 集成测试使用进程中生成的合成 `phone.dat`、临时缓存和 loopback mock；离线测试不执行 HTTP，在线测试不访问外网。仓库不保存真实来电数据。

### 推送：这个仓库双推

每次推送都同时推到 `origin`（happyjake）和 `rocrp`（github.com/rocrp/phone-check）：

```sh
git push origin main && git push rocrp main
```

新克隆先加第二个远端：`git remote add rocrp git@github.com:rocrp/phone-check.git`。

MIT
