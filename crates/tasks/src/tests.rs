use super::*;
use std::time::Instant;

fn queue(tmp: &tempfile::TempDir) -> Queue {
    Queue::open(
        tmp.path().join("tasks"),
        Arc::new(|_| Ok("We will book the room. Thanks.".into())),
        Arc::new(|| false),
    )
    .unwrap()
}

fn wait(q: &Queue, predicate: impl Fn(&Value) -> bool) -> Value {
    let start = Instant::now();
    loop {
        let state = q.call(json!({"op":"list"})).unwrap();
        if predicate(&state) {
            return state;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "{state}");
        std::thread::sleep(Duration::from_millis(10))
    }
}

fn audio(tmp: &tempfile::TempDir) -> PathBuf {
    let path = tmp.path().join("voice.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    wav.write_sample(10_i16).unwrap();
    wav.finalize().unwrap();
    path
}

fn editor() -> Value {
    json!({"op":"submit","job":{"kind":"editor","text":"Never type this"}})
}

#[test]
fn waiting_includes_handoffs_and_paused_and_workflow_is_atomic() {
    let tmp = tempfile::tempdir().unwrap();
    let q = queue(&tmp);
    let id = q.call(editor()).unwrap()["submitted"][0].clone();
    q.call(json!({"op":"pause","id":id})).unwrap();
    for _ in 1..16 {
        q.call(editor()).unwrap();
    }
    assert!(q.call(editor()).is_err());
    let state = q.call(json!({"op":"list"})).unwrap();
    assert_eq!(state["waiting"], 16);
    assert_eq!(state["workers"], 2);
    assert!(q.call(json!({"op":"workers","count":0})).is_err());
    q.call(json!({"op":"cancel","id":id})).unwrap();
    let wav = audio(&tmp);
    fs::write(tmp.path().join("Cargo.toml"), "").unwrap();
    assert!(q.call(json!({"op":"workflow","audio":wav,"project":tmp.path(),"trusted":true,"remember":"bad"})).is_err());
    let state = q.call(json!({"op":"list"})).unwrap();
    assert_eq!(state["waiting"], 15);
    assert_eq!(state["workflows"], json!([]));
    let state = q.call(json!({"op":"stop_all"})).unwrap();
    assert_eq!(state["waiting"], 0);
    assert_eq!(state["stopGeneration"], 1);
    assert!(state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["status"] == "cancelled"));
}

#[test]
fn one_owner_skips_contenders_then_runs_oldest_first() {
    let mut state = State::default();
    for resource in ["A", "A", "B", "A"] {
        state
            .add(
                Job::Draft {
                    text: "demo".into(),
                },
                vec![],
                false,
            )
            .unwrap();
        state.tasks.last_mut().unwrap().resource = resource.into();
    }
    let started = state.schedule();
    assert_eq!(started.len(), 2);
    assert_eq!(started[1].resource, "B");
    assert_eq!(state.tasks[1].status, Blocked);
    cancel(&mut state.tasks[0]);
    assert!(state.schedule().is_empty(), "still stopping");
    state.tasks[0].status = Cancelled;
    assert_eq!(state.schedule()[0].id, state.tasks[1].id);
}

#[test]
fn crash_never_replays_effects_and_exclusive_writer_survives_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let q = queue(&tmp);
    let dir = q.0.dir.clone();
    assert!(Queue::open(dir.clone(), q.0.speech.clone(), q.0.busy.clone()).is_err());
    let mut s = State {
        workers: 1,
        ..Default::default()
    };
    for _ in 0..2 {
        s.add(
            Job::Draft {
                text: "secret".into(),
            },
            vec![],
            false,
        )
        .unwrap();
    }
    assert_eq!(s.schedule().len(), 1);
    persist(&dir, &s).unwrap();
    drop(q);
    let q = queue(&tmp);
    let state = q.call(json!({"op":"list"})).unwrap();
    assert_eq!(state["tasks"][1]["status"], "interrupted");
    assert_eq!(state["tasks"][0]["status"], "paused");
    assert!(!state.to_string().contains("secret"));
    assert!(q.call(json!({"op":"resume","id":s.tasks[0].id})).is_err());
    assert!(!Path::new(state["tasks"][1]["result"].as_str().unwrap()).exists());
    assert_eq!(
        fs::metadata(dir.join("queue.json")).unwrap().mode() & 0o077,
        0
    );
}

#[test]
fn requests_are_typed_and_editor_requires_intentional_handoff() {
    let tmp = tempfile::tempdir().unwrap();
    let q = queue(&tmp);
    for bad in [
        json!({"op":"submit","job":{"kind":"shell","text":"echo hi"}}),
        json!({"op":"submit","job":{"kind":"tests","path":tmp.path()}}),
        json!({"op":"submit","job":{"kind":"report"}}),
        json!({"op":"submit","job":{"kind":"draft","text":"x"},"depends":["missing"]}),
    ] {
        assert!(q.call(bad).is_err())
    }
    let s = q.call(editor()).unwrap();
    let id = &s["submitted"][0];
    assert_eq!(s["tasks"][0]["canSave"], true);
    q.call(json!({"op":"save","id":id})).unwrap();
    let s = wait(&q, |v| v["tasks"][0]["status"] == "done");
    let path = s["tasks"][0]["result"].as_str().unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "Never type this");
    assert!(q.call(json!({"op":"save","id":id})).is_err());
    assert_eq!(q.call(json!({"op":"clear"})).unwrap()["tasks"], json!([]));
    assert!(Path::new(path).exists());
}

#[test]
fn dictation_preempts_chunks_and_stop_all_releases_worker() {
    let tmp = tempfile::tempdir().unwrap();
    let busy = Arc::new(AtomicBool::new(true));
    let b = busy.clone();
    let q = Queue::open(
        tmp.path().join("tasks"),
        Arc::new(|_| panic!("dictation owns speech")),
        Arc::new(move || b.load(Ordering::Acquire)),
    )
    .unwrap();
    let id = q
        .call(json!({"op":"submit","job":{"kind":"transcribe","path":audio(&tmp)}}))
        .unwrap()["submitted"][0]
        .clone();
    wait(&q, |s| s["tasks"][0]["detail"] == "Waiting for dictation");
    q.call(json!({"op":"pause","id":id})).unwrap();
    wait(&q, |s| s["tasks"][0]["status"] == "paused");
    q.call(json!({"op":"resume","id":id})).unwrap();
    wait(&q, |s| s["tasks"][0]["detail"] == "Waiting for dictation");
    q.call(json!({"op":"stop_all"})).unwrap();
    wait(&q, |s| s["tasks"][0]["status"] == "cancelled");
}

#[test]
fn real_cargo_outcome_controls_report_and_memory_has_no_recording() {
    let tmp = tempfile::tempdir().unwrap();
    let q = queue(&tmp);
    let wav = audio(&tmp);
    fs::write(tmp.path().join("Cargo.toml"),"[package]\nname='fixture'\nversion='0.1.0'\nedition='2021'\n[lib]\npath='lib.rs'\n[workspace]\n").unwrap();
    fs::write(
        tmp.path().join("Cargo.lock"),
        "version = 4\n[[package]]\nname='fixture'\nversion='0.1.0'\n",
    )
    .unwrap();
    for pass in [true, false] {
        fs::write(
            tmp.path().join("lib.rs"),
            format!("#[test] fn check(){{assert!({pass})}}"),
        )
        .unwrap();
        let reply=q.call(json!({"op":"workflow","audio":wav,"project":tmp.path(),"trusted":true,"remember":"meeting"})).unwrap();
        assert_eq!(reply["submitted"].as_array().unwrap().len(), 4);
        assert_eq!(reply["tasks"][3]["status"], "running");
        assert_eq!(reply["tasks"][2]["status"], "running");
        let s = wait(&q, |v| {
            v["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["status"] != "running")
        });
        assert_eq!(s["workflows"].as_array().unwrap().len(), 1);
        assert_eq!(s["tasks"][1]["result"], "- We will book the room.");
        if pass {
            assert_eq!(s["tasks"][0]["status"], "done", "{s}");
            let text = fs::read_to_string(s["tasks"][0]["result"].as_str().unwrap()).unwrap();
            assert!(text.contains("1 passed") && text.contains("book the room"));
        } else {
            assert_eq!(s["tasks"][2]["status"], "failed");
            assert_eq!(s["tasks"][0]["status"], "blocked");
            assert_eq!(s["tasks"][0]["result"], "");
        }
    }
    assert_eq!(
        q.call(json!({"op":"forget","name":"meeting"})).unwrap()["workflows"],
        json!([])
    );
}

#[test]
fn chunking_keeps_every_sample_and_has_a_separate_full_result() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("meeting.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for index in 0..270000 {
        wav.write_sample(if (208000..212000).contains(&index) {
            0_i16
        } else {
            500_i16
        })
        .unwrap();
    }
    wav.finalize().unwrap();
    let lengths = Arc::new(Mutex::new(Vec::new()));
    let record = lengths.clone();
    let q = Queue::open(
        tmp.path().join("tasks"),
        Arc::new(move |samples| {
            record.lock().unwrap().push(samples.len());
            Ok("思".repeat(900))
        }),
        Arc::new(|| false),
    )
    .unwrap();
    q.call(json!({"op":"submit","job":{"kind":"transcribe","path":path}}))
        .unwrap();
    let state = wait(&q, |v| v["tasks"][0]["status"] == "done");
    let lengths = lengths.lock().unwrap();
    assert_eq!(lengths.len(), 2);
    assert!((208000..212000).contains(&lengths[0]));
    assert_eq!(lengths.iter().sum::<usize>(), 270000);
    assert_eq!(state["tasks"][0]["truncated"], true);
    let response = q
        .call(json!({"op":"result","id":state["tasks"][0]["id"]}))
        .unwrap();
    assert_eq!(response["result"].as_str().unwrap().chars().count(), 1801);
}
