use backend::crypto::*;

fn fixture() -> (String, Envelope, ExamContent) {
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/vector1.json")).unwrap();
    (
        v["token"].as_str().unwrap().to_string(),
        serde_json::from_value(v["envelope"].clone()).unwrap(),
        serde_json::from_value(v["content"].clone()).unwrap(),
    )
}

fn meta() -> EnvelopeMeta {
    EnvelopeMeta {
        exam_id: "e1".into(),
        title: "T".into(),
        start_at: 1,
        end_at: 2,
    }
}

#[test]
fn opens_android_vector1() {
    let (token, env, expected) = fixture();
    let got = open(&env, &token).unwrap();
    assert_eq!(got, expected);
    assert_eq!(got.questions[0].points, 2.5);
    assert!(got.shuffle_questions && got.shuffle_options);
    assert!(got.questions[1].image_b64.is_some());
}

#[test]
fn round_trip() {
    let (_, _, content) = fixture();
    let env = seal(&content, "ABCD2345", meta());
    assert_eq!(
        (env.exam_id.as_str(), env.start_at, env.iterations),
        ("e1", 1, 120_000)
    );
    assert_eq!(open(&env, "ABCD2345").unwrap(), content);
    let env2 = seal(&content, "ABCD2345", meta());
    assert_ne!(env.salt_b64, env2.salt_b64);
    assert_ne!(env.iv_b64, env2.iv_b64);
}

#[test]
fn wrong_token_errors() {
    let (token, mut env, _) = fixture();
    assert!(open(&env, "WRONG123").is_err());
    env.cipher_b64 = "!!notbase64".into();
    assert!(open(&env, &token).is_err());
    let (_, mut env, _) = fixture();
    env.cipher_b64.replace_range(0..4, "AAAA"); // tampered
    assert!(open(&env, &token).is_err());
}

#[test]
fn sealed_json_has_no_is_correct_key() {
    let (_, _, content) = fixture();
    assert!(!serde_json::to_string(&content).unwrap().contains("correct"));
}

#[test]
fn points_defaults_to_one_when_absent() {
    let q: QuestionContent = serde_json::from_str(
        r#"{"id":"q","no":1,"text":"t","type":"SINGLE","options":[{"id":"a","text":"x"}]}"#,
    )
    .unwrap();
    assert_eq!(q.points, 1.0);
    assert_eq!(q.image_b64, None);
    let c: ExamContent = serde_json::from_str(r#"{"questions":[]}"#).unwrap();
    assert!(!c.shuffle_questions && !c.shuffle_options);
}

#[test]
fn absurd_iterations_rejected() {
    let (token, mut env, _) = fixture();
    for it in [0, 9_999, 1_000_001, u32::MAX] {
        env.iterations = it;
        assert!(open(&env, &token).is_err());
    }
}

#[test]
fn invalid_question_type_rejected() {
    assert!(serde_json::from_str::<QuestionContent>(
        r#"{"id":"q","no":1,"text":"t","type":"ESSAY","options":[]}"#
    )
    .is_err());
}
