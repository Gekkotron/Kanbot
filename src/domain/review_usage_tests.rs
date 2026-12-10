use super::*;

fn tokens() -> Tokens {
    Tokens {
        input: 24,
        output: 3120,
        cache_read: 211_876,
        cache_creation: 18_342,
        cost_usd: Some(0.4123575),
        num_turns: Some(7),
        model: Some("claude-sonnet-4-5".into()),
    }
}

#[test]
fn a_call_keeps_the_model_claude_named_else_the_configured_one() {
    let call = ReviewCall::new("review", 1, tokens(), Some("opus"));
    assert_eq!(call.model.as_deref(), Some("claude-sonnet-4-5"));
    let unnamed = Tokens {
        model: None,
        ..tokens()
    };
    let call = ReviewCall::new("fix", 2, unnamed.clone(), Some("opus"));
    assert_eq!((call.kind.as_str(), call.round), ("fix", 2));
    assert_eq!(call.model.as_deref(), Some("opus"));
    assert_eq!(ReviewCall::new("fix", 2, unnamed, None).model, None);
}

#[test]
fn the_log_line_names_kind_round_model_tokens_and_cost() {
    let call = ReviewCall::new("merge", 3, tokens(), None);
    assert_eq!(
        call.log_line(),
        "usage: merge 3, model claude-sonnet-4-5, tokens in 24 out 3120 cache read 211876 \
         write 18342, cost $0.4124, 7 turns"
    );
    let bare = ReviewCall::new("review", 1, Tokens::default(), None);
    assert_eq!(
        bare.log_line(),
        "usage: review 1, model default, tokens in 0 out 0 cache read 0 write 0, cost unknown"
    );
}

#[test]
fn validation_refuses_unknown_kinds_bad_rounds_and_negative_counts() {
    let ok = ReviewCall::new("review", 1, tokens(), None);
    assert_eq!(ok.validate(), Ok(()));
    let kind = ReviewCall {
        kind: "chat".into(),
        ..ok.clone()
    };
    assert_eq!(
        kind.validate().unwrap_err().0,
        "kind must be one of review, fix, merge, got \"chat\""
    );
    let round = ReviewCall {
        round: 0,
        ..ok.clone()
    };
    assert_eq!(round.validate().unwrap_err().0, "round must be 1 or more");
    for bad in [
        ReviewCall {
            output_tokens: -1,
            ..ok.clone()
        },
        ReviewCall {
            cost_usd: Some(-0.1),
            ..ok.clone()
        },
        ReviewCall {
            cost_usd: Some(f64::NAN),
            ..ok.clone()
        },
    ] {
        assert_eq!(
            bad.validate().unwrap_err().0,
            "token counts and cost must not be negative"
        );
    }
}

#[test]
fn the_body_round_trips_and_optional_fields_default() {
    let call = ReviewCall::new("fix", 1, tokens(), None);
    let back: ReviewCall = serde_json::from_value(serde_json::to_value(&call).unwrap()).unwrap();
    assert_eq!(back, call);
    let minimal: ReviewCall =
        serde_json::from_str(r#"{"kind":"review","round":1,"input_tokens":5,"output_tokens":6}"#)
            .unwrap();
    assert_eq!(
        (minimal.cache_read_tokens, minimal.cost_usd, minimal.model),
        (0, None, None)
    );
}
