//! Typed wrappers over Solana Wallet Standard feature methods.
//!
//! A feature lives at `wallet.features["solana:signTransaction"]` (etc.) as
//! an object with a method and metadata. Here we reach in via reflection,
//! build the expected input object, call the method, and decode the output.
//!
//! All feature methods are async — they return `Promise<Output>`. We wrap
//! them in `JsFuture` and expose plain `async fn`s.

use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::{prelude::*, JsCast};
use wasm_bindgen_futures::JsFuture;

use crate::error::{Error, Result};
use crate::wallet::{
    Wallet, WalletAccount, FEATURE_CONNECT, FEATURE_DISCONNECT, FEATURE_SIGN_AND_SEND_TRANSACTION,
    FEATURE_SIGN_IN, FEATURE_SIGN_MESSAGE, FEATURE_SIGN_TRANSACTION,
};

fn feature(wallet: &Wallet, id: &'static str) -> Result<JsValue> {
    let features = wallet.features();
    let feat =
        Reflect::get(&features, &JsValue::from_str(id)).map_err(|_| Error::MissingFeature(id))?;
    if feat.is_undefined() || feat.is_null() {
        return Err(Error::MissingFeature(id));
    }
    Ok(feat)
}

fn method(feature: &JsValue, name: &str) -> Result<Function> {
    Reflect::get(feature, &JsValue::from_str(name))?
        .dyn_into::<Function>()
        .map_err(|_| Error::Decode(format!("feature method `{name}` not a function")))
}

fn set(obj: &Object, key: &str, value: &JsValue) -> Result<()> {
    Reflect::set(obj, &JsValue::from_str(key), value)?;
    Ok(())
}

async fn call_promise(
    method: &Function,
    this: &JsValue,
    arg: &JsValue,
    expected_chain: Option<&str>,
) -> Result<JsValue> {
    let called = method.call1(this, arg).map_err(|e| {
        web_sys::console::error_2(&"[leptos-solana] wallet call threw:".into(), &e);
        Error::from_wallet_error(e, expected_chain)
    })?;
    let promise: Promise = called
        .dyn_into()
        .map_err(|_| Error::Decode("feature method did not return a Promise".into()))?;
    JsFuture::from(promise).await.map_err(|e| {
        web_sys::console::error_2(&"[leptos-solana] wallet promise rejected:".into(), &e);
        Error::from_wallet_error(e, expected_chain)
    })
}

// ────────────────────────── standard:connect ──────────────────────────

/// Connect to the wallet, prompting the user for approval. Returns the
/// accounts the wallet chose to expose.
pub async fn connect(wallet: &Wallet, silent: bool) -> Result<Vec<WalletAccount>> {
    let feat = feature(wallet, FEATURE_CONNECT)?;
    let connect = method(&feat, "connect")?;

    let input = Object::new();
    if silent {
        set(&input, "silent", &JsValue::from_bool(true))?;
    }

    let output = call_promise(&connect, &feat, &input, None).await?;
    let accounts_js = Reflect::get(&output, &"accounts".into())?;
    let arr: Array = accounts_js
        .dyn_into()
        .map_err(|_| Error::Decode("connect output missing `accounts` array".into()))?;
    Ok(arr
        .iter()
        .map(|v| v.unchecked_into::<WalletAccount>())
        .collect())
}

// ──────────────────────── standard:disconnect ─────────────────────────

pub async fn disconnect(wallet: &Wallet) -> Result<()> {
    let feat = feature(wallet, FEATURE_DISCONNECT)?;
    let disconnect = method(&feat, "disconnect")?;
    let promise: Promise = disconnect
        .call0(&feat)?
        .dyn_into()
        .map_err(|_| Error::Decode("disconnect did not return Promise".into()))?;
    JsFuture::from(promise).await?;
    Ok(())
}

// ─────────────────────── solana:signMessage ───────────────────────────

/// Sign an arbitrary message. Returns the 64-byte signature.
pub async fn sign_message(
    wallet: &Wallet,
    account: &WalletAccount,
    message: &[u8],
) -> Result<Vec<u8>> {
    let feat = feature(wallet, FEATURE_SIGN_MESSAGE)?;
    let sign = method(&feat, "signMessage")?;

    let input = Object::new();
    set(&input, "account", account.unchecked_ref())?;
    set(&input, "message", Uint8Array::from(message).as_ref())?;

    // solana:signMessage(...inputs) is variadic — pass ONE input, get back
    // a one-element array of outputs.
    let output = call_promise(&sign, &feat, &input, None).await?;
    let out_arr: Array = output
        .dyn_into()
        .map_err(|_| Error::Decode("signMessage did not return array".into()))?;
    let first = out_arr.get(0);
    let sig_js = Reflect::get(&first, &"signature".into())?;
    let sig: Uint8Array = sig_js
        .dyn_into()
        .map_err(|_| Error::Decode("signMessage output missing signature".into()))?;
    Ok(sig.to_vec())
}

// ─────────────────────── solana:signIn ───────────────────────

/// Sign-In with Solana request. Omitted fields use wallet defaults.
#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issued_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expiration_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<String>,
}

/// Verify the signature over the exact `signed_message` bytes on the server
/// using the account public key. Check the signed domain and server-issued nonce.
#[derive(Clone, Debug)]
pub struct SignInOutput {
    pub account: WalletAccount,
    pub signed_message: Vec<u8>,
    pub signature: Vec<u8>,
}

/// Request a structured Sign-In with Solana message from the wallet.
pub async fn sign_in(wallet: &Wallet, input: SignInInput) -> Result<SignInOutput> {
    let feat = feature(wallet, FEATURE_SIGN_IN)?;
    let sign = method(&feat, "signIn")?;
    let input = serde_wasm_bindgen::to_value(&input).map_err(|e| Error::Decode(e.to_string()))?;
    let output = call_promise(&sign, &feat, &input, None).await?;
    let outputs: Array = output
        .dyn_into()
        .map_err(|_| Error::Decode("signIn did not return an array".into()))?;
    let first = outputs.get(0);
    if !first.is_object() {
        return Err(Error::Decode("signIn missing first output".into()));
    }
    let field = |name: &str| {
        Reflect::get(&first, &name.into())
            .map_err(|_| Error::Decode(format!("cannot read signIn {name}")))
    };
    let account = field("account")?;
    if !account.is_object() || Array::is_array(&account) {
        return Err(Error::Decode("signIn missing account".into()));
    }
    let bytes = |name: &str| {
        field(name)?
            .dyn_into::<Uint8Array>()
            .map(|value| value.to_vec())
            .map_err(|_| Error::Decode(format!("signIn {name} must be a Uint8Array")))
    };
    Ok(SignInOutput {
        account: account.unchecked_into(),
        signed_message: bytes("signedMessage")?,
        signature: bytes("signature")?,
    })
}

// ─────────────────────── solana:signTransaction ────────────────────────

/// Sign a serialized transaction (bincode v1 wire format). Returns the
/// signed transaction bytes.
pub async fn sign_transaction(
    wallet: &Wallet,
    account: &WalletAccount,
    chain: &str,
    transaction: &[u8],
) -> Result<Vec<u8>> {
    let feat = feature(wallet, FEATURE_SIGN_TRANSACTION)?;
    let sign = method(&feat, "signTransaction")?;

    let input = Object::new();
    set(&input, "account", account.unchecked_ref())?;
    set(&input, "chain", &JsValue::from_str(chain))?;
    set(
        &input,
        "transaction",
        Uint8Array::from(transaction).as_ref(),
    )?;

    let output = call_promise(&sign, &feat, &input, Some(chain)).await?;
    let out_arr: Array = output
        .dyn_into()
        .map_err(|_| Error::Decode("signTransaction did not return array".into()))?;
    let first = out_arr.get(0);
    let signed_js = Reflect::get(&first, &"signedTransaction".into())?;
    let signed: Uint8Array = signed_js
        .dyn_into()
        .map_err(|_| Error::Decode("signTransaction output missing signedTransaction".into()))?;
    Ok(signed.to_vec())
}

// ──────────────────── solana:signAndSendTransaction ────────────────────

/// Sign *and* submit a transaction through the wallet's own RPC. Returns
/// the transaction signature (64 bytes).
pub async fn sign_and_send_transaction(
    wallet: &Wallet,
    account: &WalletAccount,
    chain: &str,
    transaction: &[u8],
) -> Result<Vec<u8>> {
    let feat = feature(wallet, FEATURE_SIGN_AND_SEND_TRANSACTION)?;
    let send = method(&feat, "signAndSendTransaction")?;

    let hex: String = transaction.iter().map(|b| format!("{b:02x}")).collect();
    web_sys::console::log_4(
        &"[leptos-solana] signAndSendTransaction chain=".into(),
        &JsValue::from_str(chain),
        &format!("len={} tx=", transaction.len()).into(),
        &JsValue::from_str(&hex),
    );

    let input = Object::new();
    set(&input, "account", account.unchecked_ref())?;
    set(&input, "chain", &JsValue::from_str(chain))?;
    set(
        &input,
        "transaction",
        Uint8Array::from(transaction).as_ref(),
    )?;

    let output = call_promise(&send, &feat, &input, Some(chain)).await?;
    let out_arr: Array = output
        .dyn_into()
        .map_err(|_| Error::Decode("signAndSendTransaction did not return array".into()))?;
    let first = out_arr.get(0);
    let sig_js = Reflect::get(&first, &"signature".into())?;
    let sig: Uint8Array = sig_js
        .dyn_into()
        .map_err(|_| Error::Decode("signAndSendTransaction output missing signature".into()))?;
    Ok(sig.to_vec())
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    fn mock_wallet(body: Option<&str>) -> Wallet {
        let wallet = Object::new();
        let features = Object::new();
        if let Some(body) = body {
            let feat = Object::new();
            set(&feat, "signIn", &Function::new_with_args("input", body)).unwrap();
            set(&features, FEATURE_SIGN_IN, &feat).unwrap();
        }
        set(&wallet, "features", &features).unwrap();
        wallet.unchecked_into()
    }

    #[wasm_bindgen_test]
    fn sign_in_serializes_wallet_fields() {
        let empty = serde_wasm_bindgen::to_value(&SignInInput::default()).unwrap();
        assert!(empty.is_object() && !Array::is_array(&empty));
        assert_eq!(Object::keys(empty.unchecked_ref()).length(), 0);

        let input = SignInInput {
            domain: Some("example.com".into()),
            address: Some("address".into()),
            statement: Some("Sign in".into()),
            uri: Some("https://example.com".into()),
            version: Some("1".into()),
            chain_id: Some("solana:devnet".into()),
            nonce: Some("abc12345".into()),
            issued_at: Some("2026-01-01T00:00:00Z".into()),
            expiration_time: Some("2026-01-01T00:05:00Z".into()),
            not_before: Some("2026-01-01T00:01:00Z".into()),
            request_id: Some("request".into()),
            resources: vec!["https://example.com/profile".into()],
        };
        let value = serde_wasm_bindgen::to_value(&input).unwrap();
        let actual: serde_json::Value = serde_wasm_bindgen::from_value(value).unwrap();
        assert_eq!(
            actual,
            serde_json::json!({
                "domain": "example.com",
                "address": "address",
                "statement": "Sign in",
                "uri": "https://example.com",
                "version": "1",
                "chainId": "solana:devnet",
                "nonce": "abc12345",
                "issuedAt": "2026-01-01T00:00:00Z",
                "expirationTime": "2026-01-01T00:05:00Z",
                "notBefore": "2026-01-01T00:01:00Z",
                "requestId": "request",
                "resources": ["https://example.com/profile"]
            })
        );
    }

    #[wasm_bindgen_test]
    async fn sign_in_preserves_account_and_bytes() {
        let wallet = mock_wallet(Some(
            r#"
            if (arguments.length !== 1 || input.nonce !== 'abc12345') {
                throw new Error('expected one signIn input');
            }
            this.account = { address: 'address', publicKey: new Uint8Array(32) };
            return Promise.resolve([{
                account: this.account,
                signedMessage: new Uint8Array([0, 255, 10]),
                signature: new Uint8Array([128, 1, 0])
            }, null]);
            "#,
        ));
        let input = SignInInput {
            nonce: Some("abc12345".into()),
            ..Default::default()
        };
        let output = sign_in(&wallet, input).await.unwrap();
        let feat = feature(&wallet, FEATURE_SIGN_IN).unwrap();
        let account = Reflect::get(&feat, &"account".into()).unwrap();
        assert!(Object::is(&account, &output.account));
        assert_eq!(output.signed_message, [0, 255, 10]);
        assert_eq!(output.signature, [128, 1, 0]);
    }

    #[wasm_bindgen_test]
    async fn sign_in_preserves_wallet_errors() {
        let unsupported = mock_wallet(None);
        assert!(matches!(
            sign_in(&unsupported, SignInInput::default()).await,
            Err(Error::MissingFeature(FEATURE_SIGN_IN))
        ));
        let rejected = mock_wallet(Some("return Promise.reject({code: 4001});"));
        assert!(matches!(
            sign_in(&rejected, SignInInput::default()).await,
            Err(Error::UserRejected)
        ));
    }

    #[wasm_bindgen_test]
    async fn sign_in_rejects_malformed_outputs() {
        for response in [
            "{}",
            "[]",
            "[null]",
            "[{signedMessage: bytes, signature: bytes}]",
            "[{account: null, signedMessage: bytes, signature: bytes}]",
            "[{account, signedMessage: [], signature: bytes}]",
            "[{account, signedMessage: bytes, signature: 'invalid'}]",
        ] {
            let body = format!(
                "const bytes = new Uint8Array(1);
                 const account = {{ address: 'address', publicKey: new Uint8Array(32) }};
                 return Promise.resolve({response});"
            );
            let wallet = mock_wallet(Some(&body));
            assert!(matches!(
                sign_in(&wallet, SignInInput::default()).await,
                Err(Error::Decode(_))
            ));
        }
    }
}
