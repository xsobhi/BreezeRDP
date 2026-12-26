//! Asks the system for the address of the meeting server, as every other
//! program does, and nobody else: iroh's own resolver would ask Cloudflare,
//! Google and Quad9 when the system is silent.
use iroh::dns::{BoxIter, DnsError, DnsResolver, Resolver, TxtRecordData};
use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::Mutex as Turn,
    time::{Instant, sleep, timeout},
};

/// The system may be silent for seconds after a change of network. The address
/// that worked before is tried meanwhile.
const SOON: Duration = Duration::from_millis(400);

type Found<T> = Pin<Box<dyn Future<Output = Result<BoxIter<T>, DnsError>> + Send>>;

/// Not asked more often than this: iroh asks again at once when nobody answers.
const REST: Duration = Duration::from_millis(500);

/// The clones share what they remember, and when the system was asked last.
/// One asks at a time.
#[derive(Clone, Debug, Default)]
pub struct Names(
    Arc<Mutex<Option<(String, Vec<IpAddr>)>>>,
    Arc<Turn<Option<Instant>>>,
);

impl Names {
    pub fn resolver(&self) -> DnsResolver {
        DnsResolver::custom(self.clone())
    }

    fn known(&self, host: &str) -> Vec<IpAddr> {
        let last = self.0.lock().unwrap();
        last.iter()
            .filter(|l| l.0 == host)
            .flat_map(|l| l.1.clone())
            .collect()
    }

    async fn ask(self, host: String) -> Result<Vec<IpAddr>, DnsError> {
        let known = self.known(&host);
        let asking = tokio::spawn(async move {
            let mut last = self.1.lock().await;
            if last.is_some_and(|l| l.elapsed() < REST) {
                return Some(self.known(&host));
            }
            let found: Vec<IpAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_or(vec![], |all| all.map(|a| a.ip()).collect());
            *last = Some(Instant::now());
            if !found.is_empty() {
                *self.0.lock().unwrap() = Some((host, found.clone()));
            }
            Some(found)
        });
        let asked = match known.is_empty() {
            true => asking.await.ok(),
            false => timeout(SOON, asking).await.ok().and_then(Result::ok),
        };
        let found = asked.flatten().filter(|f| !f.is_empty()).unwrap_or(known);
        if found.is_empty() {
            sleep(REST).await;
            return Err(n0_error::e!(DnsError::NoResponse));
        }
        Ok(found)
    }

    fn pick<T: Send + 'static>(&self, host: String, of: fn(IpAddr) -> Option<T>) -> Found<T> {
        let me = self.clone();
        Box::pin(async move {
            let found: Vec<T> = me.ask(host).await?.into_iter().filter_map(of).collect();
            if found.is_empty() {
                Err(n0_error::e!(DnsError::NoResponse))
            } else {
                Ok(Box::new(found.into_iter()) as BoxIter<T>)
            }
        })
    }
}

impl Resolver for Names {
    fn lookup_ipv4(&self, host: String) -> Found<Ipv4Addr> {
        self.pick(host, |a| if let IpAddr::V4(a) = a { Some(a) } else { None })
    }

    fn lookup_ipv6(&self, host: String) -> Found<Ipv6Addr> {
        self.pick(host, |a| if let IpAddr::V6(a) = a { Some(a) } else { None })
    }

    fn lookup_txt(&self, _: String) -> Found<TxtRecordData> {
        Box::pin(async { Err(n0_error::e!(DnsError::NoResponse)) })
    }

    fn clear_cache(&self) {}

    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn remembers_what_the_system_said() {
        let names = Names::default();
        let found = names.clone().ask("localhost".into()).await.unwrap();
        assert!(found.iter().all(|a| a.is_loopback()) && names.known("localhost") == found);
        assert!(names.known("other").is_empty());
        assert!(names.lookup_txt("localhost".into()).await.is_err());
        // Nobody answers for this name; what is known for it is used.
        *names.0.lock().unwrap() = Some(("nothing.invalid".into(), found.clone()));
        assert_eq!(names.ask("nothing.invalid".into()).await.unwrap(), found);
    }
}
