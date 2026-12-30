use laravel::container::Inject;
use laravel::foundation::Application;
use laravel::notification::{self, Receives};
use laravel::testing::MakesHttpRequests;
use overtrue_laravel_easy_sms::*;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn create() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("EASY_SMS_GATEWAYS", "aliyun,qcloud"),
            ("EASY_SMS_ALIYUN_ACCESS_KEY_ID", "test"),
            ("EASY_SMS_ALIYUN_ACCESS_KEY_SECRET", "test"),
            ("EASY_SMS_QCLOUD_SECRET_ID", "test"),
            ("EASY_SMS_QCLOUD_SECRET_KEY", "test"),
            ("EASY_SMS_QCLOUD_SDK_APP_ID", "test"),
        ])
        .with_providers(|providers| {
            providers.add(OvertrueEasySmsServiceProvider);
        })
        .create()
}

#[laravel::test(app = create)]
async fn loads_config_and_resolves_the_gateway_chain(app: Application) {
    let sms = app.resolve::<EasySms>().await;
    // Both gateways require a template. This exercises dispatch without network access.
    let error = sms
        .send("13800000000", &Message::text("hello"))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        Error::AllFailed(
            ["aliyun", "qcloud"]
                .map(|name| Failure {
                    gateway: name.into(),
                    error: GatewayError::Invalid("template")
                })
                .into()
        )
    );
}

struct TestGateway(Arc<AtomicUsize>);

#[async_trait]
impl Gateway for TestGateway {
    async fn send(&self, to: &PhoneNumber, message: &Payload) -> Result<Value, GatewayError> {
        assert_eq!(to.as_str(), "+15555550123");
        assert_eq!(message.content, "Shipped");
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(json!({"id": "test"}))
    }
}

struct Customer;
impl Receives<EasySmsChannel> for Customer {
    fn route(&self) -> Option<String> {
        Some("+15555550123".into())
    }
}

struct Shipped;

#[laravel::notification]
impl Shipped {
    #[via(EasySmsChannel)]
    fn easy_sms(&self, _customer: &Customer) -> Message {
        Message::text("Shipped")
    }
}

fn fake() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([("QUEUE_CONNECTION", "sync")])
        .with_providers(|providers| {
            providers.add(OvertrueEasySmsServiceProvider);
        })
        .with_services(|app| {
            let count = Arc::new(AtomicUsize::new(0));
            app.instance(EasySms::new().gateway("test", TestGateway(count.clone())));
            app.instance(count);
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/ship", async |sms: Inject<EasySms>| {
                    sms.send("+15555550123", &Message::text("Shipped"))
                        .await
                        .unwrap()
                        .gateway
                });
            });
        })
        .create()
}

#[laravel::test(app = fake)]
async fn sends_package_notification(app: Application) -> laravel::Result<()> {
    let count = app.resolve::<Arc<AtomicUsize>>().await;
    notification::to(&Customer).send(Shipped).await?;
    assert_eq!(count.load(Ordering::SeqCst), 1);
    notification::to(&Customer).queue(Shipped).await?;
    assert_eq!(count.load(Ordering::SeqCst), 2);
    Ok(())
}

#[laravel::test(app = fake)]
async fn injects_sms_in_a_host_route(app: Application) {
    app.get("/ship").await.assert_ok().assert_see("test");
    assert_eq!(
        app.resolve::<Arc<AtomicUsize>>()
            .await
            .load(Ordering::SeqCst),
        1
    );
}

fn unconfigured() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(OvertrueEasySmsServiceProvider);
        })
        .create()
}

#[laravel::test(app = unconfigured)]
async fn defaults_do_not_enable_any_gateway(app: Application) {
    let config = app.config().section::<EasySmsConfig>();
    assert_eq!(config.timeout, 5);
    assert_eq!(config.strategy, "order");
    let sms = app.resolve::<EasySms>().await;
    assert_eq!(
        sms.send("13800000000", &Message::text("hello"))
            .await
            .unwrap_err(),
        Error::NoGateways
    );
    let mut config = config.clone();
    config.gateways = vec!["yunpian".into()];
    assert!(config.build().is_err());
    config.yunpian_api_key = "fake".into();
    assert!(config.build().is_ok());
    config.strategy = "typo".into();
    assert!(config.build().is_err());
}
