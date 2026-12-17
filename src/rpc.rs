//! Minimal Solana JSON-RPC client over `gloo-net`.
//!
//! We only implement the methods a client app needs to build, submit, and
//! confirm transactions — no tokio, no `solana-client`. Extend as needed.

use std::{future::Future, pin::pin, str::FromStr, time::Duration};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use futures_util::future::{select, Either};
use gloo_net::http::Request;
use gloo_timers::future::sleep;
use serde::{Deserialize, Serialize};
use serde_json::json;
use solana_commitment_config::{CommitmentConfig, CommitmentLevel};
use solana_hash::Hash;
use solana_pubkey::Pubkey;
use wasm_bindgen::JsValue;

use crate::error::{Error, Result};

/// Minimal Solana JSON-RPC client over `gloo-net::http::Request`.
///
/// Only the methods a browser client needs to build, submit, and confirm
/// transactions are implemented. The private generic `call` helper is
/// trivial to extend — open a PR or fork if you need more methods.
///
/// # Example
///
/// ```ignore
/// use leptos_solana::prelude::*;
///
/// let rpc = RpcClient::devnet();
/// let lamports = rpc.get_balance(&account.address()).await?;
/// let blockhash = rpc.get_latest_blockhash(CommitmentConfig::confirmed()).await?;
/// ```
#[derive(Clone, Debug)]
pub struct RpcClient {
    endpoint: String,
}

impl RpcClient {
    /// Construct against an arbitrary RPC endpoint (Helius, QuickNode, local
    /// `solana-test-validator`, etc.).
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
        }
    }

    /// Public mainnet-beta endpoint.
    pub fn mainnet() -> Self {
        Self::new("https://api.mainnet-beta.solana.com")
    }
    /// Public devnet endpoint.
    pub fn devnet() -> Self {
        Self::new("https://api.devnet.solana.com")
    }
    /// Public testnet endpoint.
    pub fn testnet() -> Self {
        Self::new("https://api.testnet.solana.com")
    }

    async fn call<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<T> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let body_str = body.to_string();
        web_sys::console::log_3(
            &"[leptos-solana rpc] →".into(),
            &JsValue::from_str(&self.endpoint),
            &JsValue::from_str(&body_str),
        );

        let resp = Request::post(&self.endpoint)
            .header("content-type", "application/json")
            .body(body_str)
            .map_err(|e| Error::Rpc(e.to_string()))?
            .send()
            .await
            .map_err(|e| Error::Rpc(e.to_string()))?;

        // Read as text first so we can log the raw body even on parse failure.
        let text = resp.text().await.map_err(|e| Error::Rpc(e.to_string()))?;
        web_sys::console::log_2(
            &format!("[leptos-solana rpc] ← {method}").into(),
            &JsValue::from_str(&text),
        );

        let wrapped: RpcResponse<T> =
            serde_json::from_str(&text).map_err(|e| Error::Rpc(e.to_string()))?;

        match wrapped {
            RpcResponse::Ok { result, .. } => Ok(result),
            RpcResponse::Err { error, .. } => {
                Err(Error::Rpc(format!("{} ({})", error.message, error.code)))
            }
        }
    }

    /// Fetch a recent blockhash for inclusion in a new transaction. The
    /// wallet will typically sign against whatever blockhash you pass —
    /// use `CommitmentConfig::confirmed()` unless you have a reason not to.
    pub async fn get_latest_blockhash(&self, commitment: CommitmentConfig) -> Result<Hash> {
        #[derive(Deserialize)]
        struct Value {
            blockhash: String,
        }
        #[derive(Deserialize)]
        struct Resp {
            value: Value,
        }

        let resp: Resp = self
            .call(
                "getLatestBlockhash",
                json!([{ "commitment": commitment.commitment.to_string() }]),
            )
            .await?;
        resp.value
            .blockhash
            .parse::<Hash>()
            .map_err(|e| Error::Decode(format!("blockhash: {e}")))
    }

    /// Submit a signed, base64-encoded transaction. For the common "wallet
    /// signs and broadcasts" flow, use [`WalletContext::sign_and_send`](crate::context::WalletContext::sign_and_send)
    /// instead — this method is for cases where you already have signed bytes
    /// (e.g. from a backend) and want to broadcast them yourself.
    pub async fn send_transaction_b64(&self, signed_b64: &str) -> Result<String> {
        self.call(
            "sendTransaction",
            json!([
                signed_b64,
                { "encoding": "base64" }
            ]),
        )
        .await
    }

    /// `getBalance` in lamports. Uses `confirmed` commitment so freshly-
    /// airdropped devnet SOL shows up within a slot instead of waiting ~30s
    /// for finalization.
    pub async fn get_balance(&self, address: &str) -> Result<u64> {
        self.get_balance_with_commitment(address, CommitmentConfig::confirmed())
            .await
    }

    pub async fn get_balance_with_commitment(
        &self,
        address: &str,
        commitment: CommitmentConfig,
    ) -> Result<u64> {
        #[derive(Deserialize)]
        struct Resp {
            value: u64,
        }
        let resp: Resp = self
            .call(
                "getBalance",
                json!([address, { "commitment": commitment.commitment.to_string() }]),
            )
            .await?;
        Ok(resp.value)
    }

    /// `getSlot` - current slot the RPC node is on. Useful alongside
    /// `confirmTransaction` for freshness checks and for telling a user how
    /// far behind tip a connection is.
    pub async fn get_slot(&self) -> Result<u64> {
        self.get_slot_with_commitment(CommitmentConfig::confirmed())
            .await
    }

    pub async fn get_slot_with_commitment(&self, commitment: CommitmentConfig) -> Result<u64> {
        self.call(
            "getSlot",
            json!([{ "commitment": commitment.commitment.to_string() }]),
        )
        .await
    }

    /// `getBlockHeight` - current block height (distinct from slot; skipped
    /// slots aren't counted). Often paired with `getSlot` to diagnose fork
    /// conditions or warn the user when skip rate is high.
    pub async fn get_block_height(&self) -> Result<u64> {
        self.get_block_height_with_commitment(CommitmentConfig::confirmed())
            .await
    }

    pub async fn get_block_height_with_commitment(
        &self,
        commitment: CommitmentConfig,
    ) -> Result<u64> {
        self.call(
            "getBlockHeight",
            json!([{ "commitment": commitment.commitment.to_string() }]),
        )
        .await
    }

    /// `getMinimumBalanceForRentExemption` - lamports required to make an
    /// account of `data_len` bytes rent-exempt. Needed before creating any
    /// on-chain account.
    pub async fn get_minimum_balance_for_rent_exemption(&self, data_len: u64) -> Result<u64> {
        self.call("getMinimumBalanceForRentExemption", json!([data_len]))
            .await
    }

    /// `getAccountInfo` - read arbitrary account data. Returns `None` if the
    /// account does not exist on-chain.
    ///
    /// Uses `confirmed` commitment by default; for finalized reads call
    /// `get_account_info_with_commitment` and pass `CommitmentConfig::finalized()`.
    pub async fn get_account_info(&self, address: &str) -> Result<Option<AccountInfo>> {
        self.get_account_info_with_commitment(address, CommitmentConfig::confirmed())
            .await
    }

    pub async fn get_account_info_with_commitment(
        &self,
        address: &str,
        commitment: CommitmentConfig,
    ) -> Result<Option<AccountInfo>> {
        #[derive(Deserialize)]
        struct Resp {
            value: Option<AccountInfoRaw>,
        }
        let resp: Resp = self
            .call(
                "getAccountInfo",
                json!([
                    address,
                    {
                        "commitment": commitment.commitment.to_string(),
                        "encoding": "base64",
                    }
                ]),
            )
            .await?;
        match resp.value {
            None => Ok(None),
            Some(raw) => Ok(Some(account_info_from_raw(raw)?)),
        }
    }

    /// `getMultipleAccounts` - batch variant of `getAccountInfo`. Saves
    /// round-trips when fetching N known account addresses. The returned
    /// vector is parallel to `addresses` and uses `None` for any address
    /// that does not exist on-chain.
    pub async fn get_multiple_accounts(
        &self,
        addresses: &[&str],
    ) -> Result<Vec<Option<AccountInfo>>> {
        self.get_multiple_accounts_with_commitment(addresses, CommitmentConfig::confirmed())
            .await
    }

    pub async fn get_multiple_accounts_with_commitment(
        &self,
        addresses: &[&str],
        commitment: CommitmentConfig,
    ) -> Result<Vec<Option<AccountInfo>>> {
        #[derive(Deserialize)]
        struct Resp {
            value: Vec<Option<AccountInfoRaw>>,
        }
        let resp: Resp = self
            .call(
                "getMultipleAccounts",
                json!([
                    addresses,
                    {
                        "commitment": commitment.commitment.to_string(),
                        "encoding": "base64",
                    }
                ]),
            )
            .await?;
        resp.value
            .into_iter()
            .map(|opt| match opt {
                None => Ok(None),
                Some(raw) => Ok(Some(account_info_from_raw(raw)?)),
            })
            .collect()
    }

    /// `getTokenAccountBalance` - balance of a single SPL token account.
    ///
    /// Returns `amount` as a base-10 string in token-side units, plus
    /// `decimals` and the pre-formatted `ui_amount_string` for display.
    /// Use `ui_amount_string` rather than `ui_amount` for rendering - `f64`
    /// introduces precision drift on small fractional units.
    ///
    /// Uses `confirmed` commitment by default; for finalized reads call
    /// `get_token_account_balance_with_commitment`.
    pub async fn get_token_account_balance(&self, address: &str) -> Result<TokenAccountBalance> {
        self.get_token_account_balance_with_commitment(address, CommitmentConfig::confirmed())
            .await
    }

    pub async fn get_token_account_balance_with_commitment(
        &self,
        address: &str,
        commitment: CommitmentConfig,
    ) -> Result<TokenAccountBalance> {
        #[derive(Deserialize)]
        struct Resp {
            value: TokenAccountBalance,
        }
        let resp: Resp = self
            .call(
                "getTokenAccountBalance",
                json!([address, { "commitment": commitment.commitment.to_string() }]),
            )
            .await?;
        Ok(resp.value)
    }

    /// Look up recent signatures in input order. Unknown signatures yield `None`.
    pub async fn get_signature_statuses(
        &self,
        sigs: &[&str],
    ) -> Result<Vec<Option<SignatureStatus>>> {
        let resp: SignatureStatuses = self.call("getSignatureStatuses", json!([sigs])).await?;
        Ok(resp.value)
    }

    /// Check immediately and retry every 500 ms until the requested commitment.
    /// The timeout includes time spent waiting for RPC responses. Execution
    /// failures return [`Error::TransactionFailed`] with the original RPC payload.
    pub async fn confirm_transaction(
        &self,
        signature: &str,
        commitment: CommitmentConfig,
        timeout: Duration,
    ) -> Result<()> {
        if timeout.is_zero() {
            return Err(Error::Rpc("timeout".into()));
        }
        poll_confirmation(
            commitment,
            || async {
                let statuses = self.get_signature_statuses(&[signature]).await?;
                Ok(statuses.into_iter().next().flatten())
            },
            || sleep(Duration::from_millis(500)),
            sleep(timeout),
        )
        .await
    }

    /// `getTransaction` - fetch a landed transaction with execution logs.
    /// Returns `None` if the signature is unknown or has not yet landed.
    ///
    /// Useful for debugging: log messages, fee, and a top-level err for
    /// failed transactions are all included on the returned struct.
    ///
    /// Uses `confirmed` commitment by default; for finalized reads call
    /// `get_transaction_with_commitment`.
    pub async fn get_transaction(&self, signature: &str) -> Result<Option<TransactionStatus>> {
        self.get_transaction_with_commitment(signature, CommitmentConfig::confirmed())
            .await
    }

    pub async fn get_transaction_with_commitment(
        &self,
        signature: &str,
        commitment: CommitmentConfig,
    ) -> Result<Option<TransactionStatus>> {
        self.call(
            "getTransaction",
            json!([
                signature,
                {
                    "commitment": commitment.commitment.to_string(),
                    "encoding": "json",
                    "maxSupportedTransactionVersion": 0,
                }
            ]),
        )
        .await
    }

    /// `requestAirdrop` - dev/test convenience: ask the cluster to credit
    /// `lamports` to `address`. Returns the resulting transaction signature.
    /// Mainnet rejects this call; this is for `devnet` / `testnet` /
    /// `solana-test-validator` only.
    pub async fn request_airdrop(&self, address: &str, lamports: u64) -> Result<String> {
        self.call("requestAirdrop", json!([address, lamports]))
            .await
    }
}

/// Decoded account state returned by `getAccountInfo` / `getMultipleAccounts`.
#[derive(Clone, Debug)]
pub struct AccountInfo {
    /// Raw account data, base64-decoded into bytes.
    pub data: Vec<u8>,
    /// Owning program.
    pub owner: Pubkey,
    /// Account balance in lamports.
    pub lamports: u64,
    /// True if the account is an executable program.
    pub executable: bool,
    /// Epoch in which the account next owes rent.
    pub rent_epoch: u64,
}

/// Token account balance returned by `getTokenAccountBalance`.
///
/// `amount` is the raw integer balance as a base-10 string (token-side
/// representation; `u64::from_str` to parse). `ui_amount_string` is the
/// canonical decimal string for display - prefer it over `ui_amount` for
/// rendering since `f64` introduces precision drift on small fractional
/// units. `ui_amount` is `Option<f64>` because the Solana RPC returns
/// `null` for tokens whose balance overflows `f64`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TokenAccountBalance {
    pub amount: String,
    pub decimals: u8,
    #[serde(rename = "uiAmount", default)]
    pub ui_amount: Option<f64>,
    #[serde(rename = "uiAmountString")]
    pub ui_amount_string: String,
}

/// Execution and commitment information from `getSignatureStatuses`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SignatureStatus {
    pub slot: u64,
    /// `None` when the transaction is rooted.
    pub confirmations: Option<u64>,
    pub err: Option<serde_json::Value>,
    #[serde(rename = "confirmationStatus")]
    pub confirmation_status: Option<String>,
}

#[derive(Deserialize)]
struct SignatureStatuses {
    value: Vec<Option<SignatureStatus>>,
}

fn is_confirmed(status: Option<SignatureStatus>, commitment: CommitmentConfig) -> Result<bool> {
    let Some(status) = status else {
        return Ok(false);
    };
    if let Some(err) = status.err {
        return Err(Error::TransactionFailed(err));
    }

    use CommitmentLevel::{Confirmed, Finalized, Processed};
    let observed = match status.confirmation_status.as_deref() {
        Some("processed") => Processed,
        Some("confirmed") => Confirmed,
        Some("finalized") => Finalized,
        Some(_) => return Ok(false),
        // Older nodes require more than one confirmation for confirmed commitment.
        None => match status.confirmations {
            None => Finalized,
            Some(0 | 1) => Processed,
            Some(_) => Confirmed,
        },
    };
    Ok(match commitment.commitment {
        Processed => true,
        Confirmed => matches!(observed, Confirmed | Finalized),
        Finalized => observed == Finalized,
    })
}

async fn poll_confirmation<L, D>(
    commitment: CommitmentConfig,
    mut lookup: impl FnMut() -> L,
    mut delay: impl FnMut() -> D,
    deadline: impl Future<Output = ()>,
) -> Result<()>
where
    L: Future<Output = Result<Option<SignatureStatus>>>,
    D: Future<Output = ()>,
{
    let polling = async move {
        while !is_confirmed(lookup().await?, commitment)? {
            delay().await;
        }
        Ok(())
    };
    match select(pin!(deadline), pin!(polling)).await {
        Either::Left(_) => Err(Error::Rpc("timeout".into())),
        Either::Right((result, _)) => result,
    }
}

/// Subset of `getTransaction` response useful for debugging - slot,
/// timing, fee, log messages, and a top-level error if execution failed.
/// The full `transaction` and `inner_instructions` are intentionally
/// omitted to keep this struct small; if you need them, query the RPC
/// directly via `call`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TransactionStatus {
    pub slot: u64,
    #[serde(rename = "blockTime", default)]
    pub block_time: Option<i64>,
    #[serde(default)]
    pub meta: Option<TransactionMeta>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TransactionMeta {
    /// `None` on success, `Some(serde_json::Value)` describing the
    /// failure on error. Solana's err shape varies (InstructionError,
    /// InsufficientFundsForRent, etc.), so we surface raw JSON.
    #[serde(default)]
    pub err: Option<serde_json::Value>,
    pub fee: u64,
    #[serde(rename = "logMessages", default)]
    pub log_messages: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct AccountInfoRaw {
    /// Tuple of `[base64_string, "base64"]` when encoding=base64.
    data: (String, String),
    owner: String,
    lamports: u64,
    executable: bool,
    /// Solana wire format uses camelCase; the field arrives as `rentEpoch`.
    #[serde(rename = "rentEpoch", default)]
    rent_epoch: u64,
}

fn account_info_from_raw(raw: AccountInfoRaw) -> Result<AccountInfo> {
    let (data_b64, _encoding) = raw.data;
    let data = BASE64_STANDARD
        .decode(data_b64.as_bytes())
        .map_err(|e| Error::Decode(format!("account data: {e}")))?;
    let owner =
        Pubkey::from_str(&raw.owner).map_err(|e| Error::Decode(format!("account owner: {e}")))?;
    Ok(AccountInfo {
        data,
        owner,
        lamports: raw.lamports,
        executable: raw.executable,
        rent_epoch: raw.rent_epoch,
    })
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RpcResponse<T> {
    Ok {
        #[allow(dead_code)]
        jsonrpc: String,
        result: T,
    },
    Err {
        #[allow(dead_code)]
        jsonrpc: String,
        error: RpcError,
    },
}

#[derive(Deserialize, Serialize, Debug)]
struct RpcError {
    code: i64,
    message: String,
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready};
    use std::task::Poll;

    use futures_util::FutureExt;

    use super::*;

    fn status(level: &str) -> SignatureStatus {
        SignatureStatus {
            slot: 10,
            confirmations: Some(0),
            err: None,
            confirmation_status: Some(level.into()),
        }
    }

    #[test]
    fn batch_preserves_order_and_execution_errors() {
        let error = json!({"InstructionError": [1, {"Custom": 42}]});
        let response: RpcResponse<SignatureStatuses> = serde_json::from_value(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"context": {"slot": 11}, "value": [
                null,
                {"slot": 10, "confirmations": 0, "err": null, "confirmationStatus": "processed"},
                {"slot": 5, "confirmations": null, "err": null, "confirmationStatus": "finalized"},
                {"slot": 8, "confirmations": 3, "err": error, "confirmationStatus": "confirmed"}
            ]}
        }))
        .unwrap();
        let RpcResponse::Ok { result, .. } = response else {
            panic!("expected signature statuses");
        };
        let values = result.value;
        assert_eq!(values.len(), 4);
        assert_eq!(values[0], None);
        assert_eq!(values[1], Some(status("processed")));
        assert_eq!(
            values[2],
            Some(SignatureStatus {
                slot: 5,
                confirmations: None,
                ..status("finalized")
            })
        );
        assert!(matches!(
            is_confirmed(values[3].clone(), CommitmentConfig::confirmed()),
            Err(Error::TransactionFailed(payload)) if payload == error
        ));
    }

    #[test]
    fn commitment_matrix() {
        for (requested, expected) in [
            (CommitmentConfig::processed(), [true, true, true]),
            (CommitmentConfig::confirmed(), [false, true, true]),
            (CommitmentConfig::finalized(), [false, false, true]),
        ] {
            let actual = ["processed", "confirmed", "finalized"]
                .map(|level| is_confirmed(Some(status(level)), requested).unwrap());
            assert_eq!(actual, expected);
            assert!(!is_confirmed(None, requested).unwrap());
            let unknown = SignatureStatus {
                confirmations: None,
                ..status("unknown")
            };
            assert!(!is_confirmed(Some(unknown), requested).unwrap());
        }
    }

    #[test]
    fn legacy_confirmation_counts() {
        for (count, expected) in [
            (Some(0), [true, false, false]),
            (Some(1), [true, false, false]),
            (Some(2), [true, true, false]),
            (None, [true, true, true]),
        ] {
            let legacy: SignatureStatus = serde_json::from_value(json!({
                "slot": 10, "confirmations": count, "err": null
            }))
            .unwrap();
            let actual = [
                CommitmentConfig::processed(),
                CommitmentConfig::confirmed(),
                CommitmentConfig::finalized(),
            ]
            .map(|requested| is_confirmed(Some(legacy.clone()), requested).unwrap());
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn polls_immediately_and_delays_only_between_pending_lookups() {
        let script = [None, Some(status("processed")), Some(status("confirmed"))];
        let mut replies = script.into_iter();
        let mut delays = 0;
        poll_confirmation(
            CommitmentConfig::confirmed(),
            || ready(Ok(replies.next().unwrap())),
            || {
                delays += 1;
                ready(())
            },
            pending(),
        )
        .now_or_never()
        .unwrap()
        .unwrap();
        assert_eq!(delays, 2);
        assert_eq!(replies.len(), 0);
    }

    #[test]
    fn rpc_failure_stops_polling() {
        let result = poll_confirmation(
            CommitmentConfig::confirmed(),
            || ready(Err(Error::Rpc("offline".into()))),
            pending,
            pending(),
        )
        .now_or_never();
        assert!(matches!(result, Some(Err(Error::Rpc(msg))) if msg == "offline"));
    }

    #[test]
    fn deadline_interrupts_lookup_or_delay() {
        for stalled_lookup in [true, false] {
            let mut deadline = [Poll::Pending, Poll::Ready(())].into_iter();
            let mut polling = pin!(poll_confirmation(
                CommitmentConfig::confirmed(),
                || {
                    if stalled_lookup {
                        Either::Left(pending())
                    } else {
                        Either::Right(ready(Ok(None)))
                    }
                },
                pending,
                std::future::poll_fn(|_| deadline.next().unwrap()),
            ));
            assert!(polling.as_mut().now_or_never().is_none());
            assert!(matches!(
                polling.now_or_never(),
                Some(Err(Error::Rpc(msg))) if msg == "timeout"
            ));
        }
    }

    #[test]
    fn zero_timeout_skips_browser_calls() {
        let result = RpcClient::devnet()
            .confirm_transaction("sig", CommitmentConfig::confirmed(), Duration::ZERO)
            .now_or_never();
        assert!(matches!(result, Some(Err(Error::Rpc(msg))) if msg == "timeout"));
    }
}
