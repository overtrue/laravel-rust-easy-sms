//! Multi-gateway SMS delivery. See [EasySms] for routing and [Gateway] for custom drivers.
use std::time::Duration;

pub use async_trait::async_trait;
use indexmap::{IndexMap, IndexSet};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// The payload passed to one gateway. Positional templates use parameter insertion order.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Payload {
    pub content: String,
    pub template: String,
    pub data: IndexMap<String, String>,
    pub sign_name: Option<String>,
}

/// A default payload with optional complete replacements for individual gateways.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Message {
    payload: Payload,
    overrides: IndexMap<String, Payload>,
    gateways: Vec<String>,
}

impl Message {
    pub fn text(content: impl Into<String>) -> Self {
        Self::default().content(content)
    }

    pub fn template(template: impl Into<String>) -> Self {
        let mut message = Self::default();
        message.payload.template = template.into();
        message
    }

    pub fn content(mut self, content: impl Into<String>) -> Self {
        self.payload.content = content.into();
        self
    }

    pub fn param(mut self, key: impl Into<String>, value: impl ToString) -> Self {
        self.payload.data.insert(key.into(), value.to_string());
        self
    }

    pub fn sign_name(mut self, name: impl Into<String>) -> Self {
        self.payload.sign_name = Some(name.into());
        self
    }

    pub fn for_gateway(mut self, name: impl Into<String>, message: Message) -> Self {
        self.overrides.insert(name.into(), message.payload);
        self
    }

    pub fn via(mut self, names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.gateways = names.into_iter().map(Into::into).collect();
        self
    }

    pub fn payload_for(&self, name: &str) -> &Payload {
        self.overrides.get(name).unwrap_or(&self.payload)
    }
}

/// Local digits are preserved. International numbers are normalized to a leading plus.
pub struct PhoneNumber(String);

impl PhoneNumber {
    pub fn parse(number: &str) -> Result<Self, Error> {
        let number = number.trim();
        let international = number
            .strip_prefix('+')
            .or_else(|| number.strip_prefix("00"));
        let digits = international.unwrap_or(number);
        if !(3..=15).contains(&digits.len())
            || !digits.bytes().all(|c| c.is_ascii_digit())
            || (international.is_some() && digits.starts_with('0'))
        {
            return Err(Error::InvalidPhone);
        }
        Ok(Self(match international {
            Some(_) => format!("+{digits}"),
            None => digits.to_owned(),
        }))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn zero_prefixed(&self) -> String {
        self.0.replacen('+', "00", 1)
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GatewayError {
    #[error("missing or invalid {0}")]
    Invalid(&'static str),
    #[error("gateway timed out")]
    Timeout,
    #[error("transport error")]
    Transport,
    #[error("HTTP {0}")]
    Http(u16),
    #[error("unrecognized gateway response")]
    InvalidResponse,
    #[error("gateway rejected the message ({0})")]
    Rejected(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub gateway: String,
    pub error: GatewayError,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("invalid recipient number")]
    InvalidPhone,
    #[error("no SMS gateways configured")]
    NoGateways,
    #[error("unknown SMS gateway: {0}")]
    UnknownGateway(String),
    #[error("all SMS gateways failed: {0:?}")]
    AllFailed(Vec<Failure>),
}

pub struct Delivery {
    pub gateway: String,
    /// Provider response. May contain personal data or message text.
    pub result: Value,
    pub failures: Vec<Failure>,
}

impl std::fmt::Debug for Delivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Delivery")
            .field("gateway", &self.gateway)
            .field("failures", &self.failures)
            .finish_non_exhaustive()
    }
}

#[async_trait]
pub trait Gateway: Send + Sync {
    async fn send(&self, to: &PhoneNumber, message: &Payload) -> Result<Value, GatewayError>;
}

#[derive(Clone, Copy, Default)]
pub enum Strategy {
    #[default]
    Order,
    Random,
}

/// Sends through registered gateways in order, stopping at the first acceptance.
pub struct EasySms {
    gateways: IndexMap<String, Box<dyn Gateway>>,
    timeout: Duration,
    strategy: Strategy,
}

impl Default for EasySms {
    fn default() -> Self {
        Self {
            gateways: IndexMap::new(),
            timeout: Duration::from_secs(5),
            strategy: Strategy::Order,
        }
    }
}

impl EasySms {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn gateway(mut self, name: impl Into<String>, gateway: impl Gateway + 'static) -> Self {
        self.gateways.insert(name.into(), Box::new(gateway));
        self
    }

    pub fn strategy(mut self, strategy: Strategy) -> Self {
        self.strategy = strategy;
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub async fn send(&self, to: &str, message: &Message) -> Result<Delivery, Error> {
        self.send_via(to, message, &[]).await
    }

    /// Explicit names take precedence over the message route, then registration order.
    pub async fn send_via(
        &self,
        to: &str,
        message: &Message,
        names: &[&str],
    ) -> Result<Delivery, Error> {
        let to = PhoneNumber::parse(to)?;
        let names: IndexSet<&str> = if !names.is_empty() {
            names.iter().copied().collect()
        } else if !message.gateways.is_empty() {
            message.gateways.iter().map(String::as_str).collect()
        } else {
            self.gateways.keys().map(String::as_str).collect()
        };
        if names.is_empty() {
            return Err(Error::NoGateways);
        }
        let mut route = Vec::with_capacity(names.len());
        for name in names {
            let gateway = self
                .gateways
                .get(name)
                .ok_or_else(|| Error::UnknownGateway(name.into()))?;
            route.push((name, gateway));
        }
        if matches!(self.strategy, Strategy::Random) {
            route.shuffle(&mut rand::rng());
        }
        let mut failures = Vec::new();
        for (name, gateway) in route {
            let send = gateway.send(&to, message.payload_for(name));
            let gateway = name.to_owned();
            match tokio::time::timeout(self.timeout, send)
                .await
                .unwrap_or(Err(GatewayError::Timeout))
            {
                Ok(result) => {
                    return Ok(Delivery {
                        gateway,
                        result,
                        failures,
                    });
                }
                Err(error) => failures.push(Failure { gateway, error }),
            }
        }
        Err(Error::AllFailed(failures))
    }
}

mod gateways;
pub use gateways::{HttpGateway, Provider};
