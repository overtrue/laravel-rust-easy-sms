use super::*;
use crate::{EasySms, Message};
use serde_json::json;
use std::collections::HashMap;
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::any};

async fn local(provider: Provider, response: ResponseTemplate) -> (MockServer, HttpGateway) {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    let mut gateway = provider.build().unwrap();
    gateway.endpoint = server.uri();
    (server, gateway)
}

async fn submit(provider: Provider, message: Message, reply: Value) -> Request {
    let (server, gateway) = local(provider, ResponseTemplate::new(200).set_body_json(&reply)).await;
    let sms = EasySms::new().gateway("test", gateway);
    let delivery = sms.send("+15555550123", &message).await.unwrap();
    assert_eq!(delivery.result, reply);
    server.received_requests().await.unwrap().pop().unwrap()
}

fn form(request: &Request) -> HashMap<String, String> {
    assert_eq!(request.method, "POST");
    form_urlencoded::parse(&request.body).into_owned().collect()
}

fn yunpian() -> Provider {
    Provider::Yunpian {
        api_key: "key".into(),
        signature: "【示例】".into(),
    }
}

fn twilio() -> Provider {
    Provider::Twilio {
        account_sid: "AC123".into(),
        token: "secret".into(),
        from: "+15555550100".into(),
    }
}

#[tokio::test]
async fn aliyun_domestic_and_international_use_distinct_parameters() {
    let message = Message::template("SMS_1")
        .param("code", "12 +/&")
        .sign_name("示例");
    let req = submit(
        Provider::Aliyun {
            access_key_id: "id".into(),
            access_key_secret: "secret".into(),
            sign_name: "default".into(),
        },
        message.clone(),
        json!({"Code":"OK"}),
    )
    .await;
    assert_eq!(req.method, "GET");
    let query: HashMap<_, _> = req.url.query_pairs().into_owned().collect();
    assert_eq!(query["SignName"], "示例");
    assert_eq!(query["PhoneNumbers"], "0015555550123");
    assert_eq!(query["TemplateParam"], r#"{"code":"12 +/&"}"#);
    assert_eq!(query["Action"], "SendSms");
    assert!(!query["Signature"].is_empty());
    let req = submit(
        Provider::AliyunIntl {
            access_key_id: "id".into(),
            access_key_secret: "secret".into(),
            from: "Brand".into(),
        },
        message,
        json!({"ResponseCode":"OK"}),
    )
    .await;
    let query: HashMap<_, _> = req.url.query_pairs().into_owned().collect();
    assert_eq!(query["Action"], "SendMessageWithTemplate");
    assert_eq!(query["To"], "15555550123");
    assert_eq!(query["From"], "示例");
}

#[tokio::test]
async fn qcloud_uses_ordered_values_and_rejects_api_errors() {
    let provider = || Provider::Qcloud {
        secret_id: "id".into(),
        secret_key: "secret".into(),
        sdk_app_id: "123".into(),
        sign_name: "default".into(),
        region: "ap-guangzhou".into(),
    };
    let message = Message::template("12")
        .param("z", "0012")
        .param("a", 5)
        .sign_name("示例");
    let req = submit(
        provider(),
        message,
        json!({"Response":{"SendStatusSet":[{"Code":"Ok"}]}}),
    )
    .await;
    assert_eq!(req.headers["x-tc-action"], "SendSms");
    assert!(
        req.headers["authorization"]
            .to_str()
            .unwrap()
            .starts_with("TC3-HMAC-SHA256 Credential=id/")
    );
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["SignName"], "示例");
    assert_eq!(body["PhoneNumberSet"], json!(["+15555550123"]));
    assert_eq!(body["TemplateParamSet"], json!(["0012", "5"]));
    let gateway = provider().build().unwrap();
    for response in [
        json!({"Error":{"Code":"AuthFailure"}}),
        json!({"SendStatusSet":[{"Code":"LimitExceeded"}]}),
        json!({}),
    ] {
        assert!(gateway.check(&json!({"Response":response})).is_err());
    }
}

#[tokio::test]
async fn yunpian_handles_templates_and_does_not_repeat_signatures() {
    let req = submit(
        yunpian(),
        Message::template("123").param("code", "a +&"),
        json!({"code":0}),
    )
    .await;
    assert_eq!(req.url.path(), "/v2/sms/tpl_single_send.json");
    let fields = form(&req);
    assert_eq!(fields["tpl_value"], "%23code%23=a+%2B%26");
    assert_eq!(fields["mobile"], "+15555550123");
    for input in ["hello", "【示例】hello"] {
        let req = submit(yunpian(), Message::text(input), json!({"code":"0"})).await;
        assert_eq!(req.url.path(), "/v2/sms/single_send.json");
        assert_eq!(form(&req)["text"], "【示例】hello");
    }
}

#[tokio::test]
async fn submail_selects_international_template_path() {
    let req = submit(
        Provider::Submail {
            app_id: "id".into(),
            app_key: "secret".into(),
        },
        Message::template("project").param("name", "张三"),
        json!({"status":"success"}),
    )
    .await;
    assert_eq!(req.url.path(), "/internationalsms/xsend.json");
    assert_eq!(form(&req)["vars"], r#"{"name":"张三"}"#);
}

#[tokio::test]
async fn twilio_auth_and_rejection() {
    let req = submit(
        twilio(),
        Message::text("hello"),
        json!({"sid":"SM123", "status":"queued"}),
    )
    .await;
    assert_eq!(req.url.path(), "/2010-04-01/Accounts/AC123/Messages.json");
    assert_eq!(req.headers["authorization"], "Basic QUMxMjM6c2VjcmV0");
    assert_eq!(form(&req)["To"], "+15555550123");
    let gateway = twilio().build().unwrap();
    assert!(gateway.check(&json!({"status":"failed"})).is_err());
    assert!(
        gateway
            .check(&json!({"status":"sent","sid":"SM123","error_code":101}))
            .is_err()
    );
}

#[tokio::test]
async fn invalid_responses_are_failures_and_redirects_are_not_followed() {
    let phone = PhoneNumber::parse("13800000000").unwrap();
    let message = Message::text("private");
    for (response, expected) in [
        (
            ResponseTemplate::new(200).set_body_json(json!({"code":2,"msg":"private"})),
            GatewayError::Rejected("2".into()),
        ),
        (
            ResponseTemplate::new(200).set_body_json(json!({})),
            GatewayError::InvalidResponse,
        ),
        (
            ResponseTemplate::new(200).set_body_string("invalid"),
            GatewayError::InvalidResponse,
        ),
        (
            ResponseTemplate::new(307).insert_header("location", "/elsewhere"),
            GatewayError::Http(307),
        ),
        (ResponseTemplate::new(503), GatewayError::Http(503)),
    ] {
        let (_server, gateway) = local(yunpian(), response).await;
        assert_eq!(
            gateway
                .send(&phone, message.payload_for("test"))
                .await
                .unwrap_err(),
            expected
        );
    }
}

#[tokio::test]
async fn submail_uses_project_in_data_and_reports_provider_code() {
    let provider = Provider::Submail {
        app_id: "id".into(),
        app_key: "secret".into(),
    };
    let (server, gateway) = local(
        provider,
        ResponseTemplate::new(200).set_body_json(json!({"status":"error", "code":100})),
    )
    .await;
    let msg = Message::default().param("project", "mock-project");
    let to = PhoneNumber::parse("13800000000").unwrap();
    let err = gateway
        .send(&to, msg.payload_for("test"))
        .await
        .unwrap_err();
    assert_eq!(err, GatewayError::Rejected("100".into()));
    let req = server.received_requests().await.unwrap().pop().unwrap();
    assert_eq!(req.url.path(), "/message/xsend.json");
    assert_eq!(form(&req)["project"], "mock-project");
}
