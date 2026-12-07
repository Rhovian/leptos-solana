use js_sys::{Array, Function, Object, Reflect, Uint8Array};
use leptos::prelude::Owner;
use leptos_solana::features;
use leptos_solana::prelude::*;
use leptos_solana::wallet::{
    CHAIN_DEVNET, CHAIN_MAINNET, FEATURE_CONNECT, FEATURE_SIGN_AND_SEND_TRANSACTION,
    FEATURE_SIGN_TRANSACTION,
};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::*;

fn set_prop(obj: &Object, key: &str, value: &JsValue) {
    Reflect::set(obj, &JsValue::from_str(key), value).expect("Reflect::set failed");
}

fn get_prop(obj: &JsValue, key: &str) -> JsValue {
    Reflect::get(obj, &JsValue::from_str(key)).expect("Reflect::get failed")
}

fn make_account(pubkey: &[u8; 32], chain: &str) -> WalletAccount {
    let acc = Object::new();
    let addr = bs58::encode(pubkey).into_string();
    set_prop(&acc, "address", &JsValue::from_str(&addr));
    set_prop(
        &acc,
        "publicKey",
        Uint8Array::from(pubkey.as_slice()).as_ref(),
    );
    let chains = Array::new();
    chains.push(&JsValue::from_str(chain));
    set_prop(&acc, "chains", &chains);
    set_prop(&acc, "features", &Array::new());
    acc.unchecked_into::<WalletAccount>()
}

/// Build a mock Wallet Standard `Wallet` with `standard:connect` and an
/// optional `solana:signTransaction` implementation.
///
/// `sign_body` is the body of a JS function `(featureObj, state)` that must
/// return the `signTransaction` function to attach to `featureObj`.
/// Returns `(wallet, feature_obj_or_null, state_obj)`.
fn make_mock_wallet(
    account: &WalletAccount,
    sign_factory_body: Option<&str>,
) -> (Wallet, JsValue, Object) {
    let state = Object::new();
    set_prop(&state, "calls", &Array::new());
    set_prop(&state, "thisMatches", &Array::new());

    let features_obj = Object::new();

    // standard:connect
    let connect_feat = Object::new();
    let connect_factory = Function::new_with_args(
        "account",
        "return function() { return Promise.resolve({ accounts: [account] }); };",
    );
    let connect_fn = connect_factory
        .call1(&JsValue::NULL, account.unchecked_ref())
        .unwrap();
    set_prop(&connect_feat, "version", &JsValue::from_str("1.0.0"));
    set_prop(&connect_feat, "connect", &connect_fn);
    set_prop(&features_obj, FEATURE_CONNECT, &connect_feat);

    let sign_feat_val = if let Some(body) = sign_factory_body {
        let sign_feat = Object::new();
        set_prop(&sign_feat, "version", &JsValue::from_str("1.0.0"));
        let factory = Function::new_with_args("featureObj, state", body);
        let sign_fn = factory
            .call2(&JsValue::NULL, &sign_feat, &state)
            .expect("sign factory failed");
        set_prop(&sign_feat, "signTransaction", &sign_fn);
        set_prop(&features_obj, FEATURE_SIGN_TRANSACTION, &sign_feat);
        sign_feat.into()
    } else {
        // Expose another Solana feature (signAndSendTransaction) without signTransaction
        // to verify no silent fallback happens.
        let send_feat = Object::new();
        set_prop(&send_feat, "version", &JsValue::from_str("1.0.0"));
        set_prop(&features_obj, FEATURE_SIGN_AND_SEND_TRANSACTION, &send_feat);
        JsValue::NULL
    };

    let wallet = Object::new();
    set_prop(&wallet, "version", &JsValue::from_str("1.0.0"));
    set_prop(&wallet, "name", &JsValue::from_str("MockWallet"));
    set_prop(&wallet, "icon", &JsValue::from_str(""));
    let chains = Array::new();
    chains.push(&JsValue::from_str(CHAIN_DEVNET));
    chains.push(&JsValue::from_str(CHAIN_MAINNET));
    set_prop(&wallet, "chains", &chains);
    let accounts = Array::new();
    accounts.push(account.unchecked_ref());
    set_prop(&wallet, "accounts", &accounts);
    set_prop(&wallet, "features", &features_obj);

    (wallet.unchecked_into::<Wallet>(), sign_feat_val, state)
}

#[wasm_bindgen_test]
async fn single_prompt_variadic_dispatch() {
    let account = make_account(&[7u8; 32], CHAIN_DEVNET);
    let (wallet, _feat, state) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                state.thisMatches.push(this === featureObj);
                const args = Array.from(arguments);
                state.calls.push(args);
                const outputs = args.map((input, idx) => {
                    const out = new Uint8Array(input.transaction.length + 1);
                    out[0] = 0xa0 + idx;
                    out.set(input.transaction, 1);
                    return { signedTransaction: out };
                });
                return Promise.resolve(outputs);
            };
            "#,
        ),
    );

    let tx0: &[u8] = &[1, 2, 3];
    let tx1: &[u8] = &[4, 5, 6, 7];
    let tx2: &[u8] = &[8, 9];

    let signed = features::sign_all_transactions(&wallet, &account, CHAIN_DEVNET, &[tx0, tx1, tx2])
        .await
        .expect("bulk sign should succeed");

    // Preserves order and transformed contents.
    assert_eq!(
        signed,
        vec![
            vec![0xa0, 1, 2, 3],
            vec![0xa1, 4, 5, 6, 7],
            vec![0xa2, 8, 9],
        ]
    );

    // Invoked exactly once with `this === feature` and 3 variadic arguments.
    let calls: Array = get_prop(&state, "calls").dyn_into().unwrap();
    assert_eq!(calls.length(), 1, "expected a single wallet prompt");

    let this_matches: Array = get_prop(&state, "thisMatches").dyn_into().unwrap();
    assert_eq!(this_matches.length(), 1);
    assert_eq!(this_matches.get(0).as_bool(), Some(true));

    let first_call_args: Array = calls.get(0).dyn_into().unwrap();
    assert_eq!(first_call_args.length(), 3);

    let expected_txs = [tx0, tx1, tx2];
    for (idx, expected_bytes) in expected_txs.iter().enumerate() {
        let arg = first_call_args.get(idx as u32);
        let arg_account = get_prop(&arg, "account");
        assert!(
            Object::is(&arg_account, account.unchecked_ref()),
            "argument {idx} account mismatch"
        );
        assert_eq!(
            get_prop(&arg, "chain").as_string().as_deref(),
            Some(CHAIN_DEVNET)
        );
        let tx_u8: Uint8Array = get_prop(&arg, "transaction").dyn_into().unwrap();
        assert_eq!(tx_u8.to_vec(), *expected_bytes);
    }
}

#[wasm_bindgen_test]
async fn missing_feature_returns_err_for_non_empty_and_empty() {
    let account = make_account(&[3u8; 32], CHAIN_DEVNET);
    let (wallet, _feat, _state) = make_mock_wallet(&account, None);

    let err_non_empty =
        features::sign_all_transactions(&wallet, &account, CHAIN_DEVNET, &[&[1u8, 2, 3]])
            .await
            .expect_err("expected MissingFeature for non-empty input");
    assert!(
        matches!(err_non_empty, Error::MissingFeature(f) if f == FEATURE_SIGN_TRANSACTION),
        "unexpected error: {err_non_empty:?}"
    );

    let err_empty = features::sign_all_transactions(&wallet, &account, CHAIN_DEVNET, &[])
        .await
        .expect_err("expected MissingFeature for empty input");
    assert!(
        matches!(err_empty, Error::MissingFeature(f) if f == FEATURE_SIGN_TRANSACTION),
        "unexpected error: {err_empty:?}"
    );
}

#[wasm_bindgen_test]
async fn empty_batch_succeeds_without_invoking_wallet() {
    let account = make_account(&[4u8; 32], CHAIN_DEVNET);
    let (wallet, _feat, state) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                state.calls.push(Array.from(arguments));
                return Promise.resolve([]);
            };
            "#,
        ),
    );

    let signed = features::sign_all_transactions(&wallet, &account, CHAIN_DEVNET, &[])
        .await
        .expect("empty batch should return Ok(vec![])");
    assert!(signed.is_empty());

    let calls: Array = get_prop(&state, "calls").dyn_into().unwrap();
    assert_eq!(
        calls.length(),
        0,
        "wallet should not be invoked for empty batch"
    );
}

#[wasm_bindgen_test]
async fn error_mapping_rejected_and_sync_throw() {
    let account = make_account(&[5u8; 32], CHAIN_MAINNET);

    // Promise rejection with 4001 -> Error::UserRejected
    let (wallet_reject_4001, _, _) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                return Promise.reject({ code: 4001, message: "User rejected" });
            };
            "#,
        ),
    );
    let err =
        features::sign_all_transactions(&wallet_reject_4001, &account, CHAIN_MAINNET, &[&[1u8]])
            .await
            .expect_err("expected UserRejected");
    assert!(
        matches!(err, Error::UserRejected),
        "unexpected error: {err:?}"
    );

    // Promise rejection with 4901 -> Error::WrongChain { expected, got: None }
    let (wallet_reject_4901, _, _) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                return Promise.reject({ code: 4901, message: "Chain disconnected" });
            };
            "#,
        ),
    );
    let err =
        features::sign_all_transactions(&wallet_reject_4901, &account, CHAIN_MAINNET, &[&[1u8]])
            .await
            .expect_err("expected WrongChain");
    assert!(
        matches!(err, Error::WrongChain { ref expected, got: None } if expected == CHAIN_MAINNET),
        "unexpected error: {err:?}"
    );

    // Synchronous throw with 4001 -> Error::UserRejected
    let (wallet_throw_4001, _, _) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                throw { code: 4001, message: "User rejected sync" };
            };
            "#,
        ),
    );
    let err =
        features::sign_all_transactions(&wallet_throw_4001, &account, CHAIN_MAINNET, &[&[1u8]])
            .await
            .expect_err("expected UserRejected on sync throw");
    assert!(
        matches!(err, Error::UserRejected),
        "unexpected error: {err:?}"
    );

    // Synchronous throw with 4901 -> Error::WrongChain { expected, got: None }
    let (wallet_throw_4901, _, _) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                throw { code: 4901, message: "Wrong chain sync" };
            };
            "#,
        ),
    );
    let err =
        features::sign_all_transactions(&wallet_throw_4901, &account, CHAIN_DEVNET, &[&[1u8]])
            .await
            .expect_err("expected WrongChain on sync throw");
    assert!(
        matches!(err, Error::WrongChain { ref expected, got: None } if expected == CHAIN_DEVNET),
        "unexpected error: {err:?}"
    );
}

#[wasm_bindgen_test]
async fn malformed_outputs_return_decode_error() {
    let account = make_account(&[6u8; 32], CHAIN_DEVNET);

    // 1. Non-array output
    let (wallet_non_array, _, _) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                return Promise.resolve({ signedTransaction: new Uint8Array([1]) });
            };
            "#,
        ),
    );
    let err = features::sign_all_transactions(&wallet_non_array, &account, CHAIN_DEVNET, &[&[1u8]])
        .await
        .expect_err("expected Decode for non-array");
    assert!(matches!(err, Error::Decode(_)), "unexpected error: {err:?}");

    // 2. Truncated array (outputs.len() != transactions.len())
    let (wallet_truncated, _, _) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                return Promise.resolve([{ signedTransaction: new Uint8Array([1]) }]);
            };
            "#,
        ),
    );
    let err = features::sign_all_transactions(
        &wallet_truncated,
        &account,
        CHAIN_DEVNET,
        &[&[1u8], &[2u8]],
    )
    .await
    .expect_err("expected Decode for truncated array");
    assert!(matches!(err, Error::Decode(_)), "unexpected error: {err:?}");

    // 3. Element missing `signedTransaction`
    let (wallet_missing_field, _, _) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                return Promise.resolve([
                    { signedTransaction: new Uint8Array([1]) },
                    {}
                ]);
            };
            "#,
        ),
    );
    let err = features::sign_all_transactions(
        &wallet_missing_field,
        &account,
        CHAIN_DEVNET,
        &[&[1u8], &[2u8]],
    )
    .await
    .expect_err("expected Decode for missing signedTransaction");
    assert!(matches!(err, Error::Decode(_)), "unexpected error: {err:?}");
}

#[wasm_bindgen_test]
async fn wallet_context_typed_and_raw_round_trip() {
    let owner = Owner::new();
    let ctx = owner.with(|| provide_wallet_context(CHAIN_DEVNET));

    let payer = Pubkey::new_from_array([11u8; 32]);
    let recipient = Pubkey::new_from_array([22u8; 32]);
    let blockhash = Hash::new_from_array([33u8; 32]);

    let make_tx = |lamports: u64| -> VersionedTransaction {
        let mut data = Vec::with_capacity(12);
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&lamports.to_le_bytes());
        let ix = Instruction {
            program_id: Pubkey::new_from_array([0u8; 32]),
            accounts: vec![
                AccountMeta::new(payer, true),
                AccountMeta::new(recipient, false),
            ],
            data,
        };
        let msg = Message::new_with_blockhash(&[ix], Some(&payer), &blockhash);
        Transaction::new_unsigned(msg).into()
    };

    let tx1 = make_tx(1_000);
    let tx2 = make_tx(2_500);

    // Before connecting, both typed and raw bulk signing must return Err(Error::NoAccount).
    let err_typed = ctx
        .sign_all_transactions(&[tx1.clone(), tx2.clone()])
        .await
        .expect_err("expected NoAccount before connect");
    assert!(
        matches!(err_typed, Error::NoAccount),
        "unexpected error: {err_typed:?}"
    );

    let err_raw = ctx
        .sign_all_transactions_raw(&[&[1u8, 2, 3]])
        .await
        .expect_err("expected NoAccount before connect");
    assert!(
        matches!(err_raw, Error::NoAccount),
        "unexpected error: {err_raw:?}"
    );

    // Mock wallet that stamps deterministic signatures into serialized VersionedTransactions:
    // byte 0 is the short-vec signature count (1), bytes 1..65 are the 64-byte signature.
    let account = make_account(&[11u8; 32], CHAIN_DEVNET);
    let (wallet, _feat, state) = make_mock_wallet(
        &account,
        Some(
            r#"
            return function() {
                state.thisMatches.push(this === featureObj);
                const args = Array.from(arguments);
                state.calls.push(args);
                const outputs = args.map((input, idx) => {
                    const out = new Uint8Array(input.transaction);
                    if (out.length >= 65 && out[0] === 1) {
                        out.fill(idx + 1, 1, 65);
                    }
                    return { signedTransaction: out };
                });
                return Promise.resolve(outputs);
            };
            "#,
        ),
    );

    ctx.select(wallet);
    ctx.connect().await.expect("connect should succeed");

    // 1. Typed round-trip in a single wallet call.
    let signed_txs = ctx
        .sign_all_transactions(&[tx1.clone(), tx2.clone()])
        .await
        .expect("typed bulk sign should succeed");
    assert_eq!(signed_txs.len(), 2);
    assert_eq!(signed_txs[0].message, tx1.message);
    assert_eq!(signed_txs[0].signatures, vec![Signature::from([1u8; 64])]);
    assert_eq!(signed_txs[1].message, tx2.message);
    assert_eq!(signed_txs[1].signatures, vec![Signature::from([2u8; 64])]);

    let calls: Array = get_prop(&state, "calls").dyn_into().unwrap();
    assert_eq!(
        calls.length(),
        1,
        "typed bulk sign should make one wallet call"
    );
    let typed_call_args: Array = calls.get(0).dyn_into().unwrap();
    assert_eq!(typed_call_args.length(), 2);
    assert_eq!(
        get_prop(&typed_call_args.get(0), "chain")
            .as_string()
            .as_deref(),
        Some(CHAIN_DEVNET)
    );

    // 2. Raw round-trip after switching chain.
    ctx.set_chain(CHAIN_MAINNET);
    let raw_signed = ctx
        .sign_all_transactions_raw(&[&[0xde, 0xad], &[0xbe, 0xef]])
        .await
        .expect("raw bulk sign should succeed");
    assert_eq!(raw_signed, vec![vec![0xde, 0xad], vec![0xbe, 0xef]]);

    let calls: Array = get_prop(&state, "calls").dyn_into().unwrap();
    assert_eq!(calls.length(), 2);
    let raw_call_args: Array = calls.get(1).dyn_into().unwrap();
    assert_eq!(raw_call_args.length(), 2);
    assert_eq!(
        get_prop(&raw_call_args.get(0), "chain")
            .as_string()
            .as_deref(),
        Some(CHAIN_MAINNET)
    );

    drop(owner);
}
