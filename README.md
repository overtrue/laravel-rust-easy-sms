# EasySms for Rust

[![CI](https://github.com/overtrue/laravel-rust-easy-sms/actions/workflows/ci.yml/badge.svg)](https://github.com/overtrue/laravel-rust-easy-sms/actions/workflows/ci.yml)

[overtrue/easy-sms](https://github.com/overtrue/easy-sms) 的 Rust 实现。一次发送可指定多个网关，按顺序或随机尝试，首个网关受理后停止。每个网关可以使用独立的模板、参数、签名和正文。

| Crate | 用途 |
| --- | --- |
| [overtrue-easy-sms](https://crates.io/crates/overtrue-easy-sms) | 纯 Rust 异步客户端，使用 Tokio，可独立安装 |
| [overtrue-laravel-easy-sms](https://crates.io/crates/overtrue-laravel-easy-sms) | Laravel for Rust 0.7.0 服务提供者、配置和通知通道，已重新导出核心 API |

需要 Rust 1.99 或更高版本。以下示例通过 crates.io 安装。调用真实网关会产生短信费用，请先替换模板和收件人。

## 在 Rust 中发送

```toml
[dependencies]
overtrue-easy-sms = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use overtrue_easy_sms::{EasySms, Message, Provider};
use std::env;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let aliyun = Provider::Aliyun {
        access_key_id: env::var("EASY_SMS_ALIYUN_ACCESS_KEY_ID")?,
        access_key_secret: env::var("EASY_SMS_ALIYUN_ACCESS_KEY_SECRET")?,
        sign_name: env::var("EASY_SMS_ALIYUN_SIGN_NAME")?,
    }.build()?;
    let yunpian = Provider::Yunpian {
        api_key: env::var("EASY_SMS_YUNPIAN_API_KEY")?,
        signature: "【示例】".into(),
    }.build()?;

    let sms = EasySms::new().gateway("aliyun", aliyun).gateway("yunpian", yunpian);
    let msg = Message::template("SMS_123456")
        .param("code", "012345")
        .for_gateway("yunpian", Message::text("您的验证码是 012345"));
    let delivery = sms.send(&env::var("SMS_TEST_TO")?, &msg).await?;
    println!("受理网关 {}", delivery.gateway);
    Ok(())
}
```

- 默认按注册顺序发送。可用 `EasySms::new().strategy(Strategy::Random)` 随机排序，或用 `.timeout(Duration::from_secs(3))` 设置每次尝试的超时。
- 网关选择优先级从高到低为 `sms.send_via(to, &msg, &["aliyun"])`、`Message::via(["aliyun"])`、所有已注册网关。空列表沿用下一级。重复名称只尝试一次，未知名称在发送前报错。
- `.for_gateway(name, message)` 完整替换该网关的正文、模板、参数和签名。使用 `.sign_name("示例")` 单独指定阿里云或腾讯云签名。腾讯云按 `.param()` 的调用顺序取值。
- 号码支持本地纯数字、`+86…` 和 `0086…`，只做格式检查。国际号码建议使用带国家码的 E.164 格式。注册自定义网关请实现异步 [Gateway](https://github.com/overtrue/laravel-rust-easy-sms/blob/main/crates/overtrue-easy-sms/src/lib.rs)，参见[测试驱动](https://github.com/overtrue/laravel-rust-easy-sms/blob/main/crates/overtrue-easy-sms/tests/dispatch.rs)。

## 在 Laravel for Rust 中发送

```toml
[dependencies]
laravel-rust = { version = "=0.7.0", default-features = false }
overtrue-laravel-easy-sms = "0.1"
```

在应用的 `src/app.rs` 中注册服务提供者。

```rust
use laravel::Application;
use overtrue_laravel_easy_sms::OvertrueEasySmsServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(OvertrueEasySmsServiceProvider);
    })
```

在 `.env` 中启用所需网关。默认列表为空，未配置时发送返回 `Error::NoGateways`。超时单位为秒，策略可选 `order` 和 `random`。

```dotenv
EASY_SMS_GATEWAYS=aliyun,qcloud
EASY_SMS_STRATEGY=order
EASY_SMS_TIMEOUT=5

EASY_SMS_ALIYUN_ACCESS_KEY_ID=
EASY_SMS_ALIYUN_ACCESS_KEY_SECRET=
EASY_SMS_ALIYUN_SIGN_NAME=

EASY_SMS_QCLOUD_SECRET_ID=
EASY_SMS_QCLOUD_SECRET_KEY=
EASY_SMS_QCLOUD_SDK_APP_ID=
EASY_SMS_QCLOUD_SIGN_NAME=
EASY_SMS_QCLOUD_REGION=ap-guangzhou
```

处理函数通过 `Inject<EasySms>` 获取共享客户端。不同平台的模板编号通常不同。

```rust
use laravel::container::Inject;
use overtrue_laravel_easy_sms::{EasySms, Message};

async fn send_notice(sms: Inject<EasySms>) -> laravel::Result<String> {
    let msg = Message::template("SMS_123456").param("order", "A123")
        .for_gateway("qcloud", Message::template("789012").param("order", "A123"));
    let sent = sms.send("+8613800000000", &msg).await?;
    Ok(sent.gateway)
}
```

### 通知与队列

使用独立的 `EasySmsChannel`，保留框架自带的 `laravel::sms` 配置。接收者的 `route` 返回 `None` 时跳过该通道。

```rust
use laravel::notification::{self, Receives};
use overtrue_laravel_easy_sms::{EasySmsChannel, Message};

struct User { phone: Option<String> }

impl Receives<EasySmsChannel> for User {
    fn route(&self) -> Option<String> { self.phone.clone() }
}

struct OrderShipped;

#[laravel::notification]
impl OrderShipped {
    #[via(EasySmsChannel)]
    fn easy_sms(&self, _user: &User) -> Message {
        Message::template("SMS_123456").param("order", "A123")
            .via(["aliyun"])
    }
}

async fn notify(user: &User) -> laravel::Result<()> {
    notification::to(user).queue(OrderShipped).await?;
    Ok(())
}
```

即时发送时将 `.queue(...)` 换成 `.send(...)`。异步队列需要配置应用密钥、队列连接和 worker。测试时可用 `.with_services(...)` 注入自定义网关，见[应用测试](https://github.com/overtrue/laravel-rust-easy-sms/blob/main/crates/overtrue-laravel-easy-sms/tests/laravel.rs)。

## 网关与配置

首版支持以下六个网关。表中变量均加前缀 `EASY_SMS_`。仅需配置已启用的网关。阿里云国际版共用阿里云密钥。

| 网关名 | 消息 | 环境变量后缀 |
| --- | --- | --- |
| `aliyun` 阿里云 | 模板、命名参数 | `ALIYUN_ACCESS_KEY_ID`, `ALIYUN_ACCESS_KEY_SECRET`, `ALIYUN_SIGN_NAME` |
| `aliyunintl` 阿里云国际版 | 模板、命名参数 | `ALIYUN_ACCESS_KEY_ID`, `ALIYUN_ACCESS_KEY_SECRET`, `ALIYUN_INTL_FROM` |
| `qcloud` 腾讯云 | 模板、位置参数 | `QCLOUD_SECRET_ID`, `QCLOUD_SECRET_KEY`, `QCLOUD_SDK_APP_ID`, `QCLOUD_SIGN_NAME`, `QCLOUD_REGION` |
| `yunpian` 云片 | 正文或模板，模板优先 | `YUNPIAN_API_KEY`, `YUNPIAN_SIGNATURE` |
| `twilio` Twilio | 正文 | `TWILIO_ACCOUNT_SID`, `TWILIO_TOKEN`, `TWILIO_FROM` |
| `submail` 赛邮 | 正文或模板，正文优先 | `SUBMAIL_APP_ID`, `SUBMAIL_APP_KEY` |

## 发送结果与重试

成功时 `Delivery` 包含受理网关 `gateway`、原始 JSON 回执 `result` 和之前的失败记录 `failures`。全部失败时，`Error::AllFailed` 按尝试顺序保留每个网关的错误。请避免记录原始回执、短信正文、验证码和签名请求 URL。

**网关受理后仍可能投递失败。** 超时或回执损坏时，原网关可能已经受理，切换或队列重试可能导致重复短信。对重复发送敏感的业务应限制为单一网关，核对回执后再决定是否重发。队列遇到无效号码、错误路由或全部为永久性请求错误时停止重试。

## 开发

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

测试使用本地 HTTP 模拟服务和 Laravel 测试应用，无需真实密钥。阿里云和腾讯云签名测试使用 PHP 实现生成的固定结果。

[MIT](https://github.com/overtrue/laravel-rust-easy-sms/blob/main/LICENSE)
