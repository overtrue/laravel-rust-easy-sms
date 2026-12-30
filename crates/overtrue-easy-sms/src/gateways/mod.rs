mod aliyun;
mod qcloud;

use super::{Gateway, GatewayError, Payload, PhoneNumber, async_trait};
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use url::form_urlencoded;

pub enum Provider {
    Aliyun {
        access_key_id: String,
        access_key_secret: String,
        sign_name: String,
    },
    AliyunIntl {
        access_key_id: String,
        access_key_secret: String,
        from: String,
    },
    Qcloud {
        secret_id: String,
        secret_key: String,
        sdk_app_id: String,
        sign_name: String,
        region: String,
    },
    Yunpian {
        api_key: String,
        signature: String,
    },
    Twilio {
        account_sid: String,
        token: String,
        from: String,
    },
    Submail {
        app_id: String,
        app_key: String,
    },
}

pub struct HttpGateway {
    provider: Provider,
    client: Client,
    endpoint: String,
}

fn required(value: &str, field: &'static str) -> Result<(), GatewayError> {
    if value.trim().is_empty() {
        return Err(GatewayError::Invalid(field));
    }
    Ok(())
}

impl Provider {
    /// Validate credentials and create a reusable client. Redirects and HTTP retries
    /// are disabled so a single attempt cannot silently submit the message twice.
    pub fn build(self) -> Result<HttpGateway, GatewayError> {
        let endpoint = match &self {
            Self::Aliyun {
                access_key_id,
                access_key_secret,
                ..
            }
            | Self::AliyunIntl {
                access_key_id,
                access_key_secret,
                ..
            } => {
                required(access_key_id, "access_key_id")?;
                required(access_key_secret, "access_key_secret")?;
                if matches!(self, Self::AliyunIntl { .. }) {
                    "https://dysmsapi.ap-southeast-1.aliyuncs.com"
                } else {
                    "https://dysmsapi.aliyuncs.com"
                }
            }
            Self::Qcloud {
                secret_id,
                secret_key,
                sdk_app_id,
                region,
                ..
            } => {
                required(secret_id, "secret_id")?;
                required(secret_key, "secret_key")?;
                required(sdk_app_id, "sdk_app_id")?;
                required(region, "region")?;
                "https://sms.tencentcloudapi.com"
            }
            Self::Yunpian { api_key, .. } => {
                required(api_key, "api_key")?;
                "https://sms.yunpian.com"
            }
            Self::Twilio {
                account_sid,
                token,
                from,
            } => {
                required(account_sid, "account_sid")?;
                if !account_sid.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Err(GatewayError::Invalid("account_sid"));
                }
                required(token, "token")?;
                required(from, "from")?;
                "https://api.twilio.com"
            }
            Self::Submail { app_id, app_key } => {
                required(app_id, "app_id")?;
                required(app_key, "app_key")?;
                "https://api.mysubmail.com"
            }
        };
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| GatewayError::Transport)?;
        Ok(HttpGateway {
            provider: self,
            client,
            endpoint: endpoint.into(),
        })
    }
}

impl HttpGateway {
    fn request(&self, to: &PhoneNumber, msg: &Payload) -> Result<RequestBuilder, GatewayError> {
        let endpoint = &self.endpoint;
        let number = to.as_str();
        match &self.provider {
            Provider::Aliyun { .. } | Provider::AliyunIntl { .. } => self.aliyun(to, msg),
            Provider::Qcloud { .. } => self.qcloud(to, msg),
            Provider::Twilio {
                account_sid,
                token,
                from,
            } => {
                required(&msg.content, "content")?;
                Ok(self
                    .client
                    .post(format!(
                        "{endpoint}/2010-04-01/Accounts/{account_sid}/Messages.json"
                    ))
                    .basic_auth(account_sid, Some(token))
                    .form(&[("To", number), ("From", from), ("Body", &msg.content)]))
            }
            Provider::Yunpian { api_key, signature } => {
                let mut fields = vec![("apikey", api_key.as_str()), ("mobile", number)];
                let text;
                let action = if msg.template.is_empty() {
                    required(&msg.content, "content")?;
                    text = if msg.content.starts_with('【') {
                        msg.content.clone()
                    } else {
                        format!("{signature}{}", msg.content)
                    };
                    fields.push(("text", &text));
                    "single_send"
                } else {
                    let mut params = form_urlencoded::Serializer::new(String::new());
                    for (key, value) in &msg.data {
                        params.append_pair(&format!("#{key}#"), value);
                    }
                    text = params.finish();
                    fields.extend([("tpl_id", msg.template.as_str()), ("tpl_value", &text)]);
                    "tpl_single_send"
                };
                Ok(self
                    .client
                    .post(format!("{endpoint}/v2/sms/{action}.json"))
                    .form(&fields))
            }
            Provider::Submail { app_id, app_key } => {
                let mut fields = vec![
                    ("appid", app_id.as_str()),
                    ("signature", app_key),
                    ("to", number),
                ];
                let international = number.starts_with('+') && !number.starts_with("+86");
                let vars;
                let path = if msg.content.is_empty() {
                    let project = if msg.template.is_empty() {
                        msg.data
                            .get("project")
                            .ok_or(GatewayError::Invalid("template"))?
                    } else {
                        &msg.template
                    };
                    required(project, "template")?;
                    vars = serde_json::to_string(&msg.data)
                        .map_err(|_| GatewayError::Invalid("data"))?;
                    fields.extend([("project", project.as_str()), ("vars", &vars)]);
                    if international {
                        "internationalsms/xsend"
                    } else {
                        "message/xsend"
                    }
                } else {
                    fields.push(("content", &msg.content));
                    if international {
                        "internationalsms/send"
                    } else {
                        "sms/send"
                    }
                };
                Ok(self
                    .client
                    .post(format!("{endpoint}/{path}.json"))
                    .form(&fields))
            }
        }
    }

    fn check(&self, result: &Value) -> Result<(), GatewayError> {
        let (code, success) = match &self.provider {
            Provider::Aliyun { .. } => (&result["Code"], "OK"),
            Provider::AliyunIntl { .. } => (&result["ResponseCode"], "OK"),
            Provider::Qcloud { .. } => {
                let response = &result["Response"];
                if !response["Error"].is_null() {
                    return Err(rejection(&response["Error"]["Code"]));
                }
                let statuses = response["SendStatusSet"]
                    .as_array()
                    .filter(|list| list.len() == 1)
                    .ok_or(GatewayError::InvalidResponse)?;
                (&statuses[0]["Code"], "Ok")
            }
            Provider::Yunpian { .. } => (&result["code"], "0"),
            Provider::Submail { .. } => {
                if result["status"] != "success" && !result["code"].is_null() {
                    return Err(rejection(&result["code"]));
                }
                (&result["status"], "success")
            }
            Provider::Twilio { .. } => {
                if !result["error_code"].is_null() {
                    return Err(rejection(&result["error_code"]));
                }
                return match result["status"].as_str() {
                    Some(
                        "queued" | "accepted" | "scheduled" | "sending" | "sent" | "delivered"
                        | "read",
                    ) if result["sid"].as_str().is_some_and(|s| !s.is_empty()) => Ok(()),
                    Some("failed" | "undelivered" | "canceled") => {
                        Err(rejection(&result["status"]))
                    }
                    _ => Err(GatewayError::InvalidResponse),
                };
            }
        };
        if code == success || (success == "0" && code == 0) {
            Ok(())
        } else {
            Err(rejection(code))
        }
    }
}

fn rejection(code: &Value) -> GatewayError {
    match code {
        Value::String(s)
            if !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) =>
        {
            GatewayError::Rejected(s.clone())
        }
        Value::Number(n) => GatewayError::Rejected(n.to_string()),
        _ => GatewayError::InvalidResponse,
    }
}

#[async_trait]
impl Gateway for HttpGateway {
    async fn send(&self, to: &PhoneNumber, msg: &Payload) -> Result<Value, GatewayError> {
        let response = self.request(to, msg)?.send().await.map_err(|err| {
            if err.is_timeout() {
                GatewayError::Timeout
            } else {
                GatewayError::Transport
            }
        })?;
        if !response.status().is_success() {
            return Err(GatewayError::Http(response.status().as_u16()));
        }
        let result = response
            .json()
            .await
            .map_err(|_| GatewayError::InvalidResponse)?;
        self.check(&result)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
