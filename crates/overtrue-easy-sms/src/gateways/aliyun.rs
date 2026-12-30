use super::{GatewayError, HttpGateway, Payload, PhoneNumber, Provider, RequestBuilder, required};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, KeyInit, Mac};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha1::Sha1;
use std::collections::BTreeMap;
use time::{OffsetDateTime, macros::format_description};

const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn encode(value: &str) -> String {
    utf8_percent_encode(value, ESCAPE).to_string()
}

fn signed_query(params: BTreeMap<&str, &str>, secret: &str) -> String {
    let query = params
        .into_iter()
        .map(|(key, value)| format!("{key}={}", encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let mut mac = Hmac::<Sha1>::new_from_slice(format!("{secret}&").as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(format!("GET&%2F&{}", encode(&query)).as_bytes());
    let signature = STANDARD.encode(mac.finalize().into_bytes());
    format!("{query}&Signature={}", encode(&signature))
}

impl HttpGateway {
    pub(super) fn aliyun(
        &self,
        to: &PhoneNumber,
        msg: &Payload,
    ) -> Result<RequestBuilder, GatewayError> {
        required(&msg.template, "template")?;
        let nonce = format!("{:032x}", rand::random::<u128>());
        let time = OffsetDateTime::now_utc()
            .format(format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second]Z"
            ))
            .map_err(|_| GatewayError::Invalid("timestamp"))?;
        let data = serde_json::to_string(&msg.data).map_err(|_| GatewayError::Invalid("data"))?;
        let number = to.zero_prefixed();
        let mut params = BTreeMap::from([
            ("Format", "JSON"),
            ("SignatureMethod", "HMAC-SHA1"),
            ("SignatureVersion", "1.0"),
            ("SignatureNonce", &nonce),
            ("Timestamp", &time),
            ("TemplateCode", &msg.template),
            ("TemplateParam", &data),
        ]);
        let secret = match &self.provider {
            Provider::Aliyun {
                access_key_id,
                access_key_secret,
                sign_name,
            } => {
                let sign = msg.sign_name.as_ref().unwrap_or(sign_name);
                required(sign, "sign_name")?;
                params.extend([
                    ("AccessKeyId", access_key_id.as_str()),
                    ("RegionId", "cn-hangzhou"),
                    ("Action", "SendSms"),
                    ("Version", "2017-05-25"),
                    ("PhoneNumbers", &number),
                    ("SignName", sign),
                ]);
                access_key_secret
            }
            Provider::AliyunIntl {
                access_key_id,
                access_key_secret,
                from,
            } => {
                let from = msg.sign_name.as_ref().unwrap_or(from);
                required(from, "from")?;
                params.extend([
                    ("AccessKeyId", access_key_id.as_str()),
                    ("RegionId", "ap-southeast-1"),
                    ("Action", "SendMessageWithTemplate"),
                    ("Version", "2018-05-01"),
                    ("To", to.as_str().trim_start_matches('+')),
                    ("From", from),
                ]);
                access_key_secret
            }
            _ => unreachable!(),
        };
        Ok(self.client.get(format!(
            "{}/?{}",
            self.endpoint,
            signed_query(params, secret)
        )))
    }
}

#[test]
fn matches_php_rfc3986_signature() {
    let query = signed_query(
        BTreeMap::from([
            ("SignName", "示例 ~*+"),
            ("AccessKeyId", "id"),
            ("TemplateParam", r#"{"code":"12 34"}"#),
        ]),
        "secret",
    );
    assert!(query.ends_with("&Signature=qLE2APvsinMO7XMW15P3Qf8n2QM%3D"));
}
