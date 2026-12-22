//! Private deployment-read transport bound to the owned Graph worker.
//! An installed Azure CLI or ambient account context supplies no authority.
use super::{invalid, AppResult, OperationEvidenceContext};
use crate::graph_session::ApplicationWorker;

#[cfg(not(test))]
pub(super) struct Lease {
    session: std::sync::Arc<crate::graph_session::PriorArmSession>,
    target: OperationEvidenceContext,
}

#[cfg(not(test))]
impl Lease {
    pub(super) fn issue(
        target: &OperationEvidenceContext,
        worker: &ApplicationWorker,
        typed: bool,
    ) -> AppResult<Self> {
        if !typed
            || target.azure_cloud.as_deref() != Some("AzureCloud")
            || target.subscription_id.as_deref() != worker.subscription.as_deref()
        {
            return Err(invalid());
        }
        let tenant = target.tenant_id.as_deref().ok_or_else(invalid)?;
        crate::graph_session::PriorArmSession::enroll(worker, tenant)
            .map(|session| Self {
                session,
                target: target.clone(),
            })
            .ok_or_else(invalid)
    }

    pub(super) fn guard<T>(&self, action: impl FnOnce() -> T) -> Option<T> {
        self.session.guard(action)
    }

    pub(super) fn matches_target(&self, target: &OperationEvidenceContext) -> bool {
        &self.target == target
    }

    pub(super) async fn read(
        &self,
        target: &OperationEvidenceContext,
        parameters: serde_json::Value,
        current: impl Fn() -> bool,
    ) -> AppResult<Vec<u8>> {
        if !self.matches_target(target) {
            return Err(invalid());
        }
        self.session.read(parameters, current).await
    }
}

#[cfg(test)]
pub(super) use offline::Lease;
#[cfg(test)]
pub(crate) use offline::Replies;

#[cfg(test)]
mod offline {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
        time::Instant,
    };
    use uuid::Uuid;

    // Independent test host values. No path lookup, ambient provider or
    // executable code. This models one complete, in-memory CLI installation.
    const DISTRIBUTION: &str = "5cf1c83226c471a3555b63d70f562df4d377898d9b3d80195b503ad00e19113f";
    const TENANT: &str = "11111111-1111-4111-8111-111111111111";
    const SUBSCRIPTION: &str = "22222222-2222-4222-8222-222222222222";
    const ACCOUNT: &str = "operator@example.test";
    const SUBJECT: &str = "55347dbc0fc6b75c423a8a07c3a8295a1328a90d0b99660e6d23eabe3883faf8";

    struct Provider {
        distribution: Vec<u8>,
        configuration: Uuid,
        owner: Option<Uuid>,
        expires: Instant,
        tenant: &'static str,
        subscription: &'static str,
        cloud: &'static str,
        delegated: bool,
        account: &'static str,
        subject: &'static str,
    }

    impl Provider {
        fn eligible(&self) -> bool {
            self.expires > Instant::now()
                && !self.configuration.is_nil()
                && self.cloud == "AzureCloud"
                && self.tenant == TENANT
                && self.subscription == SUBSCRIPTION
                && self.account == ACCOUNT
                && self.delegated
                && self.subject == SUBJECT
                && hex::encode(Sha256::digest(&self.distribution)) == DISTRIBUTION
        }
    }

    // The response queue is deliberately separate from the host credential.
    // Default scripted responses can only exercise the legacy fixtures.
    #[derive(Default, Clone)]
    pub(crate) struct Replies {
        queue: Arc<Mutex<VecDeque<Vec<u8>>>>,
        provider: Option<Arc<Mutex<Provider>>>,
    }

    impl std::ops::Deref for Replies {
        type Target = Mutex<VecDeque<Vec<u8>>>;
        fn deref(&self) -> &Self::Target {
            &self.queue
        }
    }

    impl Replies {
        #[cfg(target_os = "linux")]
        pub(crate) fn admitted() -> Self {
            Self {
                provider: Some(Arc::new(Mutex::new(Provider {
                    distribution: concat!(
                        "GET\t{subscriptionId:subscriptionId,tenantId:tenantId,state:state}\n",
                        "GET\t{id:id,properties:{provisioningState:properties.provisioningState,outputs:{AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID:properties.outputs.AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID,AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID:properties.outputs.AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID}}}\n",
                        "GET\t{id:id,principalId:identity.principalId}\n",
                        "POST\t{basePath:basePath}\n",
                    ).as_bytes().to_vec(),
                    configuration: Uuid::new_v4(),
                    owner: None,
                    expires: Instant::now() + std::time::Duration::from_secs(300),
                    tenant: TENANT,
                    subscription: SUBSCRIPTION,
                    cloud: "AzureCloud",
                    delegated: true,
                    account: ACCOUNT,
                    subject: SUBJECT,
                }))),
                ..Self::default()
            }
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn assert_provider_locked_during_install(&self) {
            if let Some(provider) = &self.provider {
                // A check before installation would already have released this
                // mutex, leaving a window for the issuer to revoke the lease.
                assert!(
                    matches!(
                        provider.try_lock(),
                        Err(std::sync::TryLockError::WouldBlock)
                    ),
                    "ARM provider lease must cover selection installation"
                );
            }
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn change(&self, fault: &str) {
            let mut p = self.provider.as_ref().unwrap().lock().unwrap();
            match fault {
                "runtime" => p.distribution.push(0),
                "config" => p.configuration = Uuid::new_v4(),
                "ambient" => p.configuration = Uuid::nil(),
                "busy" => p.owner = Some(Uuid::new_v4()),
                "expired" => p.expires = Instant::now(),
                "cloud" => p.cloud = "AzureUSGovernment",
                "tenant" => p.tenant = SUBSCRIPTION,
                "subscription" => p.subscription = TENANT,
                "servicePrincipal" => p.delegated = false,
                "account" => p.account = "foreign@example.test",
                "same-name" => {
                    p.subject = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                }
                _ => panic!("unexpected provider fault"),
            }
        }
    }

    struct Held {
        provider: Arc<Mutex<Provider>>,
        configuration: Uuid,
        owner: Uuid,
        worker: ApplicationWorker,
    }

    pub(crate) struct Lease {
        held: Option<Held>,
    }

    impl Lease {
        pub(in super::super) fn issue(
            target: &OperationEvidenceContext,
            worker: &ApplicationWorker,
            typed: bool,
            replies: &Replies,
        ) -> AppResult<Self> {
            // Historical selector tests have no typed /me evidence. Never let
            // this synthetic path satisfy a typed target or vice versa.
            if !typed && replies.provider.is_none() && !worker.is_saved_review() {
                return Ok(Self { held: None });
            }
            let provider = replies.provider.as_ref().ok_or_else(invalid)?;
            let mut p = provider.try_lock().map_err(|_| invalid())?;
            if !typed
                || !p.eligible()
                || p.owner.is_some()
                || target.azure_cloud.as_deref() != Some(p.cloud)
                || target.tenant_id.as_deref() != Some(p.tenant)
                || target.subscription_id.as_deref() != Some(p.subscription)
                || worker
                    .while_arm_user(p.tenant, p.account, p.subject, || ())
                    .is_none()
            {
                return Err(invalid());
            }
            let owner = Uuid::new_v4();
            p.owner = Some(owner);
            Ok(Self {
                held: Some(Held {
                    provider: provider.clone(),
                    configuration: p.configuration,
                    owner,
                    worker: worker.clone(),
                }),
            })
        }

        // Dispatch while the exact admitted worker and provider are both held.
        pub(in super::super) fn dispatch<T>(
            &self,
            action: impl FnOnce(Option<&str>) -> T,
        ) -> Option<T> {
            match &self.held {
                Some(held) => held
                    .worker
                    .while_arm_user(TENANT, ACCOUNT, SUBJECT, || {
                        let p = held.current()?;
                        Some(action(Some(std::str::from_utf8(&p.distribution).ok()?)))
                    })
                    .flatten(),
                None => Some(action(None)),
            }
        }

        pub(in super::super) fn guard<T>(&self, action: impl FnOnce() -> T) -> Option<T> {
            let _guard = match &self.held {
                None => return Some(action()),
                Some(held) => held.current()?,
            };
            Some(action())
        }
    }

    impl Held {
        fn current(&self) -> Option<std::sync::MutexGuard<'_, Provider>> {
            let p = self.provider.try_lock().ok()?;
            (p.owner == Some(self.owner) && p.configuration == self.configuration && p.eligible())
                .then_some(p)
        }
    }

    impl Drop for Lease {
        fn drop(&mut self) {
            if let Some(held) = &self.held {
                if let Ok(mut p) = held.provider.lock() {
                    if p.owner == Some(held.owner) {
                        p.owner = None;
                    }
                }
            }
        }
    }
}
