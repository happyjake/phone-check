# iPhone / Swift 集成契约

## 方案

Rust `staticlib` + 稳定的 C ABI。相比引入 UniFFI 的生成器和绑定运行时，这个库只有一个不透明句柄、两个查询函数和两个释放函数，手写 C 头文件更小，也便于 ES100 Context App 固定审查 ABI。

产物：

- `target/aarch64-apple-ios/release/libphone_check.a`
- `include/phone_check.h`
- `include/module.modulemap`（也可改用 Xcode bridging header）

构建：

```sh
scripts/build-ios.sh
# 等价于
rustup target add aarch64-apple-ios
cargo build --release --target aarch64-apple-ios
```

如需供 Xcode / SwiftPM `.binaryTarget` 直接链接的通用 `PhoneCheck.xcframework`（含 `ios-arm64`、`ios-arm64-simulator`、`macos-arm64` 三个 slice），可运行：

```sh
scripts/build-xcframework.sh [output_path]
```

使用 `PhoneCheck.xcframework` 时直接将其加入 Xcode target（或 SwiftPM `.binaryTarget`）即可，框架内部已自带 `Headers/phone_check.h` 与 `module.modulemap`，**不要**再把 `include` 加入模块搜索路径（否则会与外部 `include/module.modulemap` 冲突）。若改为直接链接裸静态库 `libphone_check.a`，再将 `include` 加入模块搜索路径。Swift 中统一使用 `import PhoneCheck`。TLS 使用 rustls，不需要 OpenSSL。

## 数据与线程

App 将 `phone.dat` 和 `vcards.json` 放在 Bundle 或 App 沙盒中，读取后交给 `phone_checker_new`。构造函数复制两份数据；之后 Swift 可以释放输入缓冲区。构造和 `phone_checker_lookup_json` **绝不联网**，也不会读取 CLI 的环境变量或缓存目录。

句柄不可变且线程安全，可同时进行多个离线查询。`phone_checker_free` 必须等所有使用该句柄的调用结束后执行。在线查询是同步阻塞 API，应在后台队列调用，不能在主线程调用。

## ABI、返回值与所有权

| C 函数 | 用途 | 所有权 |
|---|---|---|
| `phone_checker_new(dat_bytes, dat_len, vcards_json, error_out)` | 复制数据并创建句柄 | 成功句柄由调用者用 `phone_checker_free` 释放；失败时 `error_out` 可能收到字符串，用 `phone_checker_string_free` 释放 |
| `phone_checker_lookup_json(handle, raw_number)` | 快速离线查询 | 返回字符串由调用者用 `phone_checker_string_free` 释放 |
| `phone_checker_lookup_online_json(handle, raw_number, timeout_ms)` | 显式在线查询；0 表示 6000 ms | 同上 |
| `phone_checker_free(handle)` | 销毁句柄 | 接受 NULL；活句柄只能释放一次 |
| `phone_checker_string_free(text)` | 释放错误/结果字符串 | 接受 NULL；每个返回字符串只能释放一次 |

`raw_number` 和 `vcards_json` 是 NUL 结尾的 UTF-8 C 字符串。DAT 指针必须覆盖 `dat_len` 个可读字节，长度 0 时允许 NULL。

两个查询函数返回以下 UTF-8 JSON envelope：

```json
{"ok":true,"result":{"number":"100000","shape":"short","verdict":{"label":"短号/政务热线（非黄页）","reasons":[]}}}
```

失败时：

```json
{"ok":false,"error":"raw number is null"}
```

`result` 与 CLI `results[]` 使用同一结构：`geo`、`yellow`、`online` 及嵌套可选字段为 `None` 时省略，字段使用 camelCase（例如 `areaCode`、`tencentCode`、`cardType`）。在线源失败是非致命降级，表现为相应可选字段省略，不是整个 envelope 失败。

所有导出函数都在 ABI 边界捕获 Rust panic，不让其展开到 Swift。NULL 结果只表示内部分配/序列化失败等无法构造 JSON 的情况，调用者应把它当作查询失败并降级，而不是重试释放。

## Swift 离线示例

```swift
import Foundation
import PhoneCheck

final class CallerLookup {
    private var handle: OpaquePointer?

    init(datURL: URL, yellowURL: URL) throws {
        let dat = try Data(contentsOf: datURL)
        let yellow = try String(contentsOf: yellowURL, encoding: .utf8)
        var error: UnsafeMutablePointer<CChar>?
        defer { phone_checker_string_free(error) }

        handle = yellow.withCString { json in
            dat.withUnsafeBytes { bytes in
                phone_checker_new(
                    bytes.bindMemory(to: UInt8.self).baseAddress,
                    bytes.count,
                    json,
                    &error
                )
            }
        }
        if handle == nil {
            let message = error.map { String(cString: $0) } ?? "unknown constructor error"
            throw NSError(domain: "PhoneCheck", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: message])
        }
    }

    /// Entirely offline; suitable for the first lookup when a call arrives.
    func lookup(_ rawNumber: String) -> [String: Any]? {
        guard let handle else { return nil }
        let json = rawNumber.withCString {
            phone_checker_lookup_json(handle, $0)
        }
        guard let json else { return nil }
        defer { phone_checker_string_free(json) }
        let data = Data(String(cString: json).utf8)
        return try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    }

    deinit {
        phone_checker_free(handle)
    }
}
```

## ES100 Context App 来电流程

1. 来电事件到达后，在后台队列调用 `phone_checker_lookup_json`，先得到离线归属地、黄页和 verdict。
2. 只有产品策略明确需要众包标签时，才调用 `phone_checker_lookup_online_json`，建议 `timeout_ms` 为 2000–4000；在线查询不能阻塞离线结果展示。
3. App 解码 envelope，按自己的隐私与通知策略决定是否发送 **本地、time-sensitive** 通知，帮助用户选择是否接听。
4. 通知创建、权限申请、来电事件接入和 UI 都由 Context App 实现，不属于这个仓库；本库不会自行发送通知，也不会在后台隐式联网。
