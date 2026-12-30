use super::{GatewayError, HttpGateway, Payload, PhoneNumber, Provider, RequestBuilder, required};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::json;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

const CONTENT_TYPE: &str = "application/json; charset=utf-8";
const HOST: &str = "sms.tencentcloudapi.com";

fn hmac(key: &[u8], input: &str) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(input.as_bytes());
    mac.finalize().into_bytes().into()
}

fn authorization(id: &str, key: &str, now: OffsetDateTime, body: &str) -> String {
    let date = now.date().to_string();
    let timestamp = now.unix_timestamp();
    let scope = format!("{date}/sms/tc3_request");
    let hash = |text: &str| hex::encode(Sha256::digest(text.as_bytes()));
    let request = format!(
        "POST\n/\n\ncontent-type:{CONTENT_TYPE}\nhost:{HOST}\n\ncontent-type;host\n{}",
        hash(body)
    );
    let input = format!("TC3-HMAC-SHA256\n{timestamp}\n{scope}\n{}", hash(&request));
    let date_key = hmac(format!("TC3{key}").as_bytes(), &date);
    let signing_key = hmac(&hmac(&date_key, "sms"), "tc3_request");
    let signature = hex::encode(hmac(&signing_key, &input));
    format!(
        "TC3-HMAC-SHA256 Credential={id}/{scope}, SignedHeaders=content-type;host, Signature={signature}"
    )
}

impl HttpGateway {
    pub(super) fn qcloud(
        &self,
        to: &PhoneNumber,
        msg: &Payload,
    ) -> Result<RequestBuilder, GatewayError> {
        let Provider::Qcloud {
            secret_id,
            secret_key,
            sdk_app_id,
            sign_name,
            region,
        } = &self.provider
        else {
            unreachable!()
        };
        required(&msg.template, "template")?;
        let body = json!({
            "PhoneNumberSet": [to.as_str()],
            "SmsSdkAppId": sdk_app_id,
            "SignName": msg.sign_name.as_ref().unwrap_or(sign_name),
            "TemplateId": msg.template,
            "TemplateParamSet": msg.data.values().collect::<Vec<_>>(),
        })
        .to_string();
        let now = OffsetDateTime::now_utc();
        Ok(self
            .client
            .post(&self.endpoint)
            .header(
                "Authorization",
                authorization(secret_id, secret_key, now, &body),
            )
            .header("Content-Type", CONTENT_TYPE)
            .header("X-TC-Action", "SendSms")
            .header("X-TC-Region", region)
            .header("X-TC-Timestamp", now.unix_timestamp().to_string())
            .header("X-TC-Version", "2021-01-11")
            .body(body))
    }
}

#[test]
fn matches_php_tc3_signature() {
    let now = OffsetDateTime::from_unix_timestamp(1700000000).unwrap();
    assert_eq!(
        authorization("id", "secret", now, r#"{"example":"hello"}"#),
        "TC3-HMAC-SHA256 Credential=id/2023-11-14/sms/tc3_request, SignedHeaders=content-type;host, Signature=7075b8bebddedcfaf7cd44a4215aa0ba52b9e45f9a50372b3e042f2ec01e2e59"
    );
}
