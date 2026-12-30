use overtrue_easy_sms::*;
use serde_json::{Value, json};

struct Driver(&'static str);

#[async_trait]
impl Gateway for Driver {
    async fn send(&self, to: &PhoneNumber, msg: &Payload) -> Result<Value, GatewayError> {
        match self.0 {
            "slow" => std::future::pending().await,
            "reject" => Err(GatewayError::Rejected("quota".into())),
            "skip" => panic!("unexpected attempt"),
            _ => Ok(json!([to.as_str(), msg.content, msg.template, msg.data])),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn falls_back_and_stops_on_acceptance() {
    let sms = EasySms::new()
        .gateway("a", Driver("reject"))
        .gateway("b", Driver("slow"))
        .gateway("c", Driver("accept"))
        .gateway("d", Driver("skip"));
    let msg =
        Message::text("hello").for_gateway("c", Message::template("SMS_1").param("code", 1234));
    let sent = sms.send(" 008613800000000 ", &msg).await.unwrap();
    assert_eq!(sent.gateway, "c");
    assert_eq!(
        sent.result,
        json!(["+8613800000000", "", "SMS_1", {"code":"1234"}])
    );
    assert_eq!(
        sent.failures,
        [
            Failure {
                gateway: "a".into(),
                error: GatewayError::Rejected("quota".into())
            },
            Failure {
                gateway: "b".into(),
                error: GatewayError::Timeout
            }
        ]
    );
}

#[tokio::test]
async fn routes_are_validated_before_sending_and_duplicates_run_once() {
    let sms = EasySms::new()
        .gateway("default", Driver("skip"))
        .gateway("bad", Driver("reject"))
        .gateway("good", Driver("accept"));
    let msg = Message::text("hello").via(["bad", "bad", "good"]);
    let sent = sms.send("13800000000", &msg).await.unwrap();
    assert_eq!(sent.gateway, "good");
    assert_eq!(sent.failures.len(), 1);
    let explicit = sms.send_via("13800000000", &msg, &["good"]).await.unwrap();
    assert!(explicit.failures.is_empty());
    assert!(matches!(
        sms.send_via("13800000000", &msg, &["default", "typo"])
            .await,
        Err(Error::UnknownGateway(_))
    ));
    assert!(matches!(
        EasySms::new()
            .send("13800000000", &Message::text("test"))
            .await,
        Err(Error::NoGateways)
    ));
}

#[tokio::test]
async fn random_strategy_returns_every_failure_once() {
    let sms = EasySms::new()
        .strategy(Strategy::Random)
        .gateway("a", Driver("reject"))
        .gateway("b", Driver("reject"));
    let Err(Error::AllFailed(failures)) = sms.send("13800000000", &Message::text("test")).await
    else {
        panic!()
    };
    let mut names: Vec<_> = failures.iter().map(|f| f.gateway.as_str()).collect();
    names.sort();
    assert_eq!(names, ["a", "b"]);
}

#[test]
fn number_formats_and_invalid_input() {
    for bad in [
        "",
        "+",
        "++86",
        "+0123456",
        "00012345",
        "138,139",
        "1-2-3",
        "1234567890123456",
    ] {
        assert!(PhoneNumber::parse(bad).is_err());
    }
    for input in ["+15555550123", "0015555550123"] {
        let to = PhoneNumber::parse(input).unwrap();
        assert_eq!(to.as_str(), "+15555550123");
        assert_eq!(to.zero_prefixed(), "0015555550123");
    }
    assert_eq!(
        PhoneNumber::parse("13800000000").unwrap().zero_prefixed(),
        "13800000000"
    );
}
