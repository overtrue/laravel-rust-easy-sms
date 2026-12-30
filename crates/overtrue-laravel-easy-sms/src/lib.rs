//! EasySms for Laravel Rust, via dependency injection or Laravel notifications.
use laravel::config::{Config, Env, Section};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::notification;
use laravel::queue::Refused;
pub use overtrue_easy_sms::*;
use std::time::Duration;

#[derive(Clone, Section)]
pub struct EasySmsConfig {
    #[env("EASY_SMS_GATEWAYS", separator = ",")]
    pub gateways: Vec<String>,
    #[env("EASY_SMS_STRATEGY", default = "order")]
    pub strategy: String,
    #[env("EASY_SMS_TIMEOUT", default = 5)]
    pub timeout: u64,
    #[env("EASY_SMS_ALIYUN_ACCESS_KEY_ID")]
    pub aliyun_access_key_id: String,
    #[env("EASY_SMS_ALIYUN_ACCESS_KEY_SECRET")]
    pub aliyun_access_key_secret: String,
    #[env("EASY_SMS_ALIYUN_SIGN_NAME")]
    pub aliyun_sign_name: String,
    #[env("EASY_SMS_ALIYUN_INTL_FROM")]
    pub aliyun_intl_from: String,
    #[env("EASY_SMS_QCLOUD_SECRET_ID")]
    pub qcloud_secret_id: String,
    #[env("EASY_SMS_QCLOUD_SECRET_KEY")]
    pub qcloud_secret_key: String,
    #[env("EASY_SMS_QCLOUD_SDK_APP_ID")]
    pub qcloud_sdk_app_id: String,
    #[env("EASY_SMS_QCLOUD_SIGN_NAME")]
    pub qcloud_sign_name: String,
    #[env("EASY_SMS_QCLOUD_REGION", default = "ap-guangzhou")]
    pub qcloud_region: String,
    #[env("EASY_SMS_YUNPIAN_API_KEY")]
    pub yunpian_api_key: String,
    #[env("EASY_SMS_YUNPIAN_SIGNATURE")]
    pub yunpian_signature: String,
    #[env("EASY_SMS_TWILIO_ACCOUNT_SID")]
    pub twilio_account_sid: String,
    #[env("EASY_SMS_TWILIO_TOKEN")]
    pub twilio_token: String,
    #[env("EASY_SMS_TWILIO_FROM")]
    pub twilio_from: String,
    #[env("EASY_SMS_SUBMAIL_APP_ID")]
    pub submail_app_id: String,
    #[env("EASY_SMS_SUBMAIL_APP_KEY")]
    pub submail_app_key: String,
}

impl EasySmsConfig {
    pub fn build(&self) -> laravel::Result<EasySms> {
        let strategy = match self.strategy.as_str() {
            "order" => Strategy::Order,
            "random" => Strategy::Random,
            _ => return Err(GatewayError::Invalid("EASY_SMS_STRATEGY").into()),
        };
        if self.timeout == 0 {
            return Err(GatewayError::Invalid("EASY_SMS_TIMEOUT").into());
        }
        let mut sms = EasySms::new()
            .strategy(strategy)
            .timeout(Duration::from_secs(self.timeout));
        for name in self.gateways.iter().map(|s| s.trim()) {
            let provider = match name {
                "aliyun" => Provider::Aliyun {
                    access_key_id: self.aliyun_access_key_id.clone(),
                    access_key_secret: self.aliyun_access_key_secret.clone(),
                    sign_name: self.aliyun_sign_name.clone(),
                },
                "aliyunintl" => Provider::AliyunIntl {
                    access_key_id: self.aliyun_access_key_id.clone(),
                    access_key_secret: self.aliyun_access_key_secret.clone(),
                    from: self.aliyun_intl_from.clone(),
                },
                "qcloud" => Provider::Qcloud {
                    secret_id: self.qcloud_secret_id.clone(),
                    secret_key: self.qcloud_secret_key.clone(),
                    sdk_app_id: self.qcloud_sdk_app_id.clone(),
                    sign_name: self.qcloud_sign_name.clone(),
                    region: self.qcloud_region.clone(),
                },
                "yunpian" => Provider::Yunpian {
                    api_key: self.yunpian_api_key.clone(),
                    signature: self.yunpian_signature.clone(),
                },
                "twilio" => Provider::Twilio {
                    account_sid: self.twilio_account_sid.clone(),
                    token: self.twilio_token.clone(),
                    from: self.twilio_from.clone(),
                },
                "submail" => Provider::Submail {
                    app_id: self.submail_app_id.clone(),
                    app_key: self.submail_app_key.clone(),
                },
                _ => return Err(Error::UnknownGateway(name.into()).into()),
            };
            sms = sms.gateway(name, provider.build()?);
        }
        Ok(sms)
    }
}

pub struct OvertrueEasySmsServiceProvider;

impl ServiceProvider for OvertrueEasySmsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.singleton(async |app| app.config().section::<EasySmsConfig>().build());
    }
}

/// Package notification channel. The route is the recipient's phone number.
#[derive(Clone, Copy)]
pub struct EasySmsChannel;

#[notification::channel(name = "overtrue-easy-sms")]
impl EasySmsChannel {
    async fn send(to: String, message: Message) -> laravel::Result<()> {
        let sms = laravel::resolve::<EasySms>().await?;
        match sms.send(&to, &message).await {
            Ok(_) => Ok(()),
            Err(Error::AllFailed(errors)) if errors.iter().any(|f| retryable(&f.error)) => {
                Err(Error::AllFailed(errors).into())
            }
            Err(error) => Err(Refused::new(error.to_string()).into()),
        }
    }
}

// Match Laravel's queue handling for invalid requests and permanent HTTP failures.
fn retryable(error: &GatewayError) -> bool {
    match error {
        GatewayError::Invalid(_) => false,
        GatewayError::Http(status @ 400..=499) => matches!(status, 408 | 409 | 429),
        _ => true,
    }
}

#[test]
fn classifies_delivery_failures() {
    assert!(!retryable(&GatewayError::Invalid("template")));
    assert!(!retryable(&GatewayError::Http(401)));
    for status in [408, 409, 429, 503] {
        assert!(retryable(&GatewayError::Http(status)));
    }
    assert!(retryable(&GatewayError::Timeout));
}
