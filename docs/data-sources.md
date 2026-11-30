# 数据来源笔记（2026-11-30 实测）

这份笔记记录 phone-check 用到的和评估过的数据源，以及从国内网络实测的结果。所有「能用」都指当天从一台国内 Mac 用 curl 直接请求成功。

## 一、归属地（省/市/邮编/区号/运营商）

`phone.dat` 是事实标准，源自 [ls0f/phone](https://github.com/ls0f/phone)，各语言实现共用同一个二进制格式：

| 项目 | 语言 | 数据版本 | 备注 |
|---|---|---|---|
| [pangongzi/phone](https://github.com/pangongzi/phone) | PHP + dat | **2025.02**，517,258 号段 | phone-check 用的就是它的 `src/data/phone.dat` |
| [dannyhu926/phone_location](https://github.com/dannyhu926/phone_location) | SQL | **2026.04**，516,470 条 | MySQL/MSSQL dump，含 isp、post_code、area_code，最新 |
| [ls0f/phone](https://github.com/ls0f/phone) | Python | 2023.12 | pip 包 `phone` |
| [xluohome/phonedata](https://github.com/xluohome/phonedata) | Go | 2023.02 | |
| [EeeMt/phone-number-geo](https://github.com/EeeMt/phone-number-geo) | Java | 2025.02 | 数据来自 pangongzi |
| [vincascm/phonedata](https://github.com/vincascm/phonedata)、[Wangnov/phone-lookup-rs](https://github.com/Wangnov/phone-lookup-rs) | Rust | | |
| [bytebeats/phone-geo](https://github.com/bytebeats/phone-geo) | Kotlin | | |
| [20326/packme](https://github.com/20326/packme) | 打包工具 | 2025.03 | 附 CSV |

文件格式：

```
| 4 bytes  版本号（ASCII，2502 = 2025-02）
| 4 bytes  第一个索引项的偏移（uint32 LE）
| 记录区    "<省>|<市>|<邮编>|<区号>\0"
| 索引区    每项 9 字节，到文件尾，按号段升序：
|          前 7 位号段 uint32 LE | 记录偏移 uint32 LE | 卡类型 uint8
```

坑：号段是 `uint32`，不是 7 字节 ASCII。按 ASCII 解析会一个都查不到。

卡类型：1 移动、2 联通、3 电信、4 电信虚拟、5 联通虚拟、6 移动虚拟、7 广电、8 广电虚拟。

只覆盖手机号。固话按区号判断，phone-check 从 dat 的记录区归纳出「区号 → 省市」表，不另维护。

在线兜底（归属地）：`https://cx.shouji.360.cn/phonearea.php?number=<前 7 位以上>` → `{"code":0,"data":{"province":"北京","city":"","sp":"移动"}}`，免 key，虚拟运营商显示为「小米移动」这类名字。

## 二、黄页（机构/企业官方号）

[metowolf/vCards](https://github.com/metowolf/vCards)（6k★）：`data/<分类>/<机构>.yaml`，`basic.cellPhone` 列表，20 个分类 321 个文件，分类含快递物流（17 个：顺丰、京东物流、中通、圆通、韵达、申通、极兔、德邦、EMS、丰巢、菜鸟、达达、闪送…）、外卖订餐（美团外卖、饿了么、盒马、瑞幸、肯德基…）、政府机构、金融银行等。

它自己也用 114 百事通、百度手机卫士、中国可信号码数据中心做查询。

## 三、众包标记（骚扰 / 营销 / 快递 / 外卖 / 机构）

标记数据由用户在 360、腾讯、百度、电话邦、泰迪熊、搜狗、各家 OEM 的手机管家里打的标签汇聚而成，**没有任何一家提供正式开放的查询 API**。能用的都是申诉页背后的查询接口或第三方代理。

### 腾讯手机管家 —— 官方、免 key、JSONP

- 手机/95xxx/1010xxxx：`https://yun.m.qq.com/core/sjg/moblie_phone_type?phone=<号码>&callback=cb` → `cb({"data":1,"reCode":0})`
  - `data`：0 无标记、1 机构电话、2 广告营销、4 商业营销、5 商户认证
- 座机：`https://yun.m.qq.com/core/sjg/phone_type_uncode?phone=<座机>&callback=cb` → `cb({"data":"商业营销","reCode":0})`，非座机返回 `reCode:-200`
- 来源是申诉页 `https://yun.m.qq.com/shouguan/audit/` 加载的 `style/js/main.js`
- 只有粗分类，没有「快递/外卖」这种细标签

### tmini.net —— 第三方爬虫代理，无 SLA

知乎上两篇宣传「10 个/13 个免费号码标记接口」的文章列的都是它。实测大部分接口已返回 `{"code":215,"msg":"管理员设置当前接口必须携带ckey请求！"}`，仍开放：

- `/api/PhoneInfo?phone=<号码>` → `{"code":0,"data":{"IsHave":1,"Province":"北京","City":"北京","CardType":"移动","Text":"骚扰电话","LogoUrl":null}}`
  - `Text` 是细标签：快递送餐、圆通快递、房产中介、骚扰电话、疑似诈骗、顺丰速运、国家反诈…
  - 95xxx 等官方号也有（Text 为机构名，LogoUrl 指向 `api.app.code-abc.com`）
- `/api/txbeiyong1?phone=<号码>[&action=mobile]` → 腾讯的镜像

限频 5–60 次/分钟（两篇文章说法不一）。个人低频够用，别依赖。

### 百度号码认证平台 —— 有反爬

`haoma.baidu.com` 的搜索是 `POST https://haoma.baidu.com/api/v1/search`，body `{"page":1,"size":10,"search":"<号码>","user_search":"","card_type":"number"}`，但必须附带 `abclite-2055`（BCat）生成的反爬 token，否则 `{"code":400,"message":"请求参数异常"}`。要用得跑无头浏览器。

正式付费渠道：百度智能云「号码安全服务 SPNS」的号码标记接口，量包预付费。

### 其他

- 电话邦 `dianhua.cn`：前端 JS 用 `_0x` 混淆器重度混淆，没去逆向
- 搜狗号码通 `haoma.sogou.com`、360 申诉站 `haomashensu.360.cn`：从国内网络直接 TLS 握手失败/空响应
- 华为、小米、泰迪熊（`teddymobile.cn/numberComplain`）、联通、移动：查询只在各自 App 或申诉流程里，没有公开 HTTP 接口
- 中国信通院「码号服务平台」/「一号通查」（微信公众号）：聚合 7 家平台的标记查询与一键清除，只有公众号入口
- 付费聚合：聚合数据「来电号码显示 API」（`apis.juhe.cn/mobileVerify/query`，标签 1 骚扰电话 2 推销 3 中介 4 快递送餐 5 疑似诈骗…）、聚美智数 Jumdata 多平台标记（异步任务）

### 号码形态本身

- `95xxx`（5–6 位）：工信部核配的全国统一客服号段，企业官方
- `1010xxxx`：企业总机
- `400/800`：企业客服
- `170/171/162/165/167` 等虚拟运营商：多为隐私号，外卖/快递/网约车/中介/电销共用
- 其余 `1[3-9]` 开头：普通手机号
