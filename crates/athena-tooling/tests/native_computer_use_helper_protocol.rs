#![forbid(unsafe_code)]

use athena_tooling::computer_use::{
    cad_fallback::{verify_cad_stl_output, CadApplication, CadFallback},
    helper_protocol::{
        HelperProcessBackend, HelperRequest, HelperResponse, Request, MAX_FRAME_BYTES,
        PROTOCOL_VERSION,
    },
    *,
};
use serde_json::json;
use sha2::{Digest, Sha256};

fn frame(value: serde_json::Value) -> Vec<u8> {
    let mut data = value.to_string().into_bytes();
    data.push(b'\n');
    data
}

fn text_request(text: String) -> HelperRequest {
    HelperRequest {
        version: PROTOCOL_VERSION,
        id: 1,
        request: Request::Resolve {
            action: InputAction::TypeText(text),
        },
    }
}

#[test]
fn outbound_limit_includes_lf_and_json_escaping() {
    let overhead = text_request("a".into()).to_frame().unwrap().len() - 1;
    let limit = MAX_FRAME_BYTES - overhead;
    let exact = text_request("x".repeat(limit)).to_frame().unwrap();
    assert_eq!(exact.len(), MAX_FRAME_BYTES);
    assert!(exact.capacity() <= MAX_FRAME_BYTES);
    assert_eq!(exact.last(), Some(&b'\n'));
    for oversized in [
        "x".repeat(limit + 1),
        "\"".repeat(limit / 2 + 1),
        "a".repeat(4 * MAX_FRAME_BYTES),
    ] {
        assert_eq!(
            text_request(oversized).to_frame(),
            Err(ComputerUseError::HelperProtocol)
        );
    }
}

#[test]
fn physical_backends_remain_disabled_and_unverified() {
    for platform in [Platform::MacOs, Platform::Windows] {
        assert_eq!(
            platform.descriptor().activation,
            BackendActivation::DisabledByDefault
        );
        assert_ne!(
            platform.descriptor().verification,
            HostVerification::VerifiedOnHost
        );
        assert!(platform.check_activation(NativeMode::Default).is_err());
        for mode in [NativeMode::Default, NativeMode::HostAcceptance] {
            assert!(HelperProcessBackend::open(platform, mode, 123, 1).is_err());
        }
    }
}

#[test]
fn strict_request_schema_and_line_limits() {
    let good = frame(json!({"version":1,"id":1,"request":{"op":"discover"}}));
    let request = HelperRequest::from_frame(&good).unwrap();
    HelperRequest::from_frame(&request.to_frame().unwrap()).unwrap();
    for malformed in [
        "{",
        "[1,1,{\"op\":\"discover\"}]",
        r#"{"version":1,"id":1,"id":1,"request":{"op":"observe"}}"#,
        r#"{"version":1,"id":1,"request":{"op":"discover","op":"observe"}}"#,
        r#"{"version":1,"id":1,"request":{"op":"discover","extra":1}}"#,
        r#"{"version":1,"id":1,"request":{"op":"invent"}}"#,
        r#"{"version":2,"id":1,"request":{"op":"observe"}}"#,
        r#"{"version":1,"id":0,"request":{"op":"observe"}}"#,
        r#"{"version":1,"id":1,"request":{"op":"observe"},"pid":12}"#,
        r#"{"version":1,"request":{"op":"observe"}}"#,
        r#"{"version":1,"id":1,"request":{"op":"resolve","action":{"Click":[1,2]}}}"#,
        r#"{"version":1,"id":1,"request":{"op":"resolve","action":{"Click":{"x":1e400,"y":2}}}}"#,
        r#"{"version":1,"id":1,"request":{"op":"resolve","action":{"Click":{"x":NaN,"y":0}}}}"#,
        r#"{"version":1,"id":1,"request":{"op":"resolve","action":{"KeyChord":["A\u0085"]}}}"#,
        r#"{"version":1,"id":1,"request":{"op":"resolve","action":{"TypeText":"a\nb"}}}"#,
        r#"{"version":1,"id":2,"request":{"op":"dispatch","target":2,"action":"Focus"}}"#,
    ] {
        assert!(
            HelperRequest::from_frame(format!("{malformed}\n").as_bytes()).is_err(),
            "{malformed}"
        );
    }
    assert!(HelperRequest::from_frame(good.trim_ascii_end()).is_err());
    assert!(HelperRequest::from_frame(&[b"\t", &good[..]].concat()).is_err());
    let mut padded = good;
    padded.pop();
    padded.resize(MAX_FRAME_BYTES - 1, b' ');
    padded.push(b'\n');
    HelperRequest::from_frame(&padded).unwrap();
    padded.insert(0, b' ');
    assert!(HelperRequest::from_frame(&padded).is_err());
}

#[test]
fn responses_must_match_the_outstanding_request_and_schema() {
    let request = HelperRequest::from_frame(&frame(
        json!({"version":1,"id":7,"request":{"op":"discover"}}),
    ))
    .unwrap();
    let response = json!({"version":1,"id":7,"response":{"op":"discover","scope":{"title":"App","pid":2,"window":3}}});
    let decoded = HelperResponse::from_frame(&frame(response.clone()), &request).unwrap();
    HelperResponse::from_frame(&decoded.to_frame(&request).unwrap(), &request).unwrap();
    for (path, replacement) in [
        ("/id", json!(8)),
        ("/version", json!(0)),
        ("/response", json!({"op":"dispatch"})),
        (
            "/response/scope",
            json!({"title":"App","pid":2,"window":3,"extra":1}),
        ),
        ("/response/scope", json!([2, 3, "App"])),
        ("/response/scope/title", json!("bad\u{7f}")),
        ("/response/scope/pid", json!(-2)),
    ] {
        let mut invalid = response.clone();
        *invalid.pointer_mut(path).unwrap() = replacement;
        assert!(
            HelperResponse::from_frame(&frame(invalid), &request).is_err(),
            "{path}"
        );
    }
}

#[test]
fn application_routes_exhaust_all_higher_tiers() {
    use AutomationTier::*;
    let priority = [OfficialApiOrMcp, CliOrSdk, ScriptAutomation, ComputerUse];
    for app in [
        CadApplication::FreeCad,
        CadApplication::KiCad,
        CadApplication::SafeTestApp,
    ] {
        for mask in 1..16 {
            let available: Vec<_> = priority
                .iter()
                .enumerate()
                .rev()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, &tier)| tier)
                .collect();
            let best = *available.last().unwrap();
            assert_eq!(
                CadFallback::select(app, &available).unwrap().selected(),
                best
            );
            if available.contains(&ComputerUse) {
                let ladder = ExecutionLadder::select(&available, Some("inspect manually")).unwrap();
                assert_eq!(ladder.execution_tier(), best);
            }
        }
    }
}

#[test]
fn cad_export_checks_topology_volume_and_exact_bytes() {
    let triangles = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
    let points = [[0_f32, 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let mut bytes = vec![0; 80];
    bytes.extend(4_u32.to_le_bytes());
    for triangle in triangles {
        bytes.extend([0; 12]);
        for index in triangle {
            for coord in points[index] {
                bytes.extend(coord.to_le_bytes());
            }
        }
        bytes.extend([0; 2]);
    }
    let receipt = verify_cad_stl_output(&bytes, 2, 0.16..=0.17).unwrap();
    assert!(receipt.watertight);
    assert_eq!(receipt.euler_characteristic, 2);
    assert_eq!(receipt.signed_volume, 1. / 6.);
    assert_eq!(receipt.sha256, format!("{:x}", Sha256::digest(&bytes)));
    assert!(verify_cad_stl_output(&bytes, 0, 0.16..=0.17).is_err());
    assert!(verify_cad_stl_output(&bytes, 2, 1.0..=2.0).is_err());
    bytes.truncate(bytes.len() - 50);
    bytes[80..84].copy_from_slice(&3_u32.to_le_bytes());
    assert!(verify_cad_stl_output(&bytes, 1, 0.0..=1.0).is_err());
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use athena_tooling::computer_use::dispatch::*;
    use rustix::process::{kill_process, waitpid, Pid, Signal, WaitOptions};
    use std::{
        fs::OpenOptions,
        io::Write,
        sync::{Arc, Barrier},
        thread,
        time::{Duration, Instant},
    };
    use tokio_util::sync::CancellationToken;
    use ActionOutcome::{Applied, Denied};
    use ComputerUseError as Error;

    struct Fixture {
        controller: SafeDispatchController<HelperProcessBackend>,
        operator: OperatorControl,
        lease: DispatchLease,
        cancel: CancellationToken,
        pid: Pid,
    }

    impl Fixture {
        fn new(window: u64) -> Self {
            Self::with_ttl(window, DispatchConfig::default().lease_ttl)
        }
        fn with_ttl(window: u64, lease_ttl: Duration) -> Self {
            let backend =
                HelperProcessBackend::simulated_adapter(123, window, Duration::from_secs(3))
                    .unwrap();
            let pid = Pid::from_raw(backend.process_id().unwrap() as i32).unwrap();
            let route =
                CadFallback::select(CadApplication::SafeTestApp, &[AutomationTier::ComputerUse])
                    .unwrap();
            let config = DispatchConfig {
                min_interval: Duration::from_nanos(1),
                lease_ttl,
            };
            let (controller, operator) = SafeDispatchController::bind(
                backend,
                route.ladder(),
                "123",
                &window.to_string(),
                config,
            )
            .unwrap();
            let lease = controller.acquire_lease().unwrap();
            Self {
                controller,
                operator,
                lease,
                pid,
                cancel: CancellationToken::new(),
            }
        }
        fn observe(&self, action: &InputAction<f64>) -> DispatchObservation {
            self.controller
                .observe(&self.lease, action, &self.cancel)
                .unwrap()
        }
        fn dispatch(&mut self, obs: &mut DispatchObservation) -> ActionOutcome {
            let grant = self
                .operator
                .approve_dispatch(obs, ApprovalLevel::Standard)
                .unwrap();
            self.controller
                .dispatch(&self.lease, obs, Some(grant), &self.cancel)
                .outcome
        }
        fn count(&self) -> usize {
            self.observe(&InputAction::Focus)
                .target()
                .node
                .label
                .strip_prefix("Events ")
                .unwrap()
                .parse()
                .unwrap()
        }
    }

    fn reaped(pid: Pid) {
        assert!(!std::path::Path::new(&format!("/proc/{}", pid.as_raw_nonzero())).exists());
        assert!(matches!(
            waitpid(Some(pid), WaitOptions::NOHANG),
            Err(rustix::io::Errno::CHILD)
        ));
    }

    #[test]
    fn real_dispatch_is_unverified_before_spawn_in_both_modes() {
        for platform in [Platform::Windows, Platform::MacOs] {
            for mode in [NativeMode::Default, NativeMode::HostAcceptance] {
                assert!(matches!(
                    HelperProcessBackend::open(platform, mode, 123, 1),
                    Err(Error::UnverifiedOnLinuxHost)
                ));
            }
        }
        let backend =
            HelperProcessBackend::simulated_adapter(123, 1, Duration::from_secs(2)).unwrap();
        let pid = Pid::from_raw(backend.process_id().unwrap() as i32).unwrap();
        let ladder = ExecutionLadder::select(
            &[
                AutomationTier::ComputerUse,
                AutomationTier::ScriptAutomation,
            ],
            Some("inspect"),
        )
        .unwrap();
        assert!(matches!(
            SafeDispatchController::bind(backend, &ladder, "123", "1", DispatchConfig::default()),
            Err(Error::HigherTierSelected)
        ));
        reaped(pid);
    }

    #[test]
    fn child_round_trips_every_action_and_rejects_approval_replay() {
        let mut f = Fixture::new(10);
        let mut denied = f.observe(&InputAction::Focus);
        assert_eq!(
            f.controller
                .dispatch(&f.lease, &mut denied, None, &f.cancel)
                .outcome,
            Denied(Error::ApprovalRequired)
        );
        let actions = [
            InputAction::Click { x: 1.0, y: 2.5 },
            InputAction::Focus,
            InputAction::KeyChord(vec!["A".into()]),
            InputAction::TypeText("bracket (α)".into()),
            InputAction::Scroll { dx: -1, dy: 1 },
        ];
        for (i, action) in actions.iter().enumerate() {
            let mut obs = f.observe(action);
            assert_eq!(obs.target().node.label, format!("Events {i}"));
            assert_eq!(f.dispatch(&mut obs), Applied);
            assert_eq!(f.dispatch(&mut obs), Denied(Error::ObservationConsumed));
        }
        assert_eq!(f.count(), 5);
        for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(matches!(
                f.controller
                    .observe(&f.lease, &InputAction::Click { x, y: 0. }, &f.cancel),
                Err(Error::InvalidInput)
            ));
        }
        let pid = f.pid;
        drop(f);
        reaped(pid);
    }

    #[test]
    fn stale_wrong_grant_changed_target_and_revoked_lease_deliver_no_event() {
        let mut f = Fixture::new(11);
        let mut stale = f.observe(&InputAction::Focus);
        thread::sleep(OBSERVATION_TTL);
        assert_eq!(f.dispatch(&mut stale), Denied(Error::StaleObservation));
        let mut first = f.observe(&InputAction::Focus);
        let mut second = f.observe(&InputAction::Focus);
        let wrong = f
            .operator
            .approve_dispatch(&first, ApprovalLevel::Standard)
            .unwrap();
        assert_eq!(
            f.controller
                .dispatch(&f.lease, &mut second, Some(wrong), &f.cancel)
                .outcome,
            Denied(Error::ApprovalMismatch)
        );
        let mut changed = f.observe(&InputAction::Focus);
        assert_eq!(f.dispatch(&mut first), Applied);
        assert_eq!(f.dispatch(&mut changed), Denied(Error::ElementChanged));
        let mut obs = f.observe(&InputAction::Focus);
        let grant = f
            .operator
            .approve_dispatch(&obs, ApprovalLevel::Standard)
            .unwrap();
        f.operator.take_over().unwrap();
        f.operator.resume().unwrap();
        assert_eq!(
            f.controller
                .dispatch(&f.lease, &mut obs, Some(grant), &f.cancel)
                .outcome,
            Denied(Error::LeaseRevoked)
        );
        f.lease = f.controller.acquire_lease().unwrap();
        assert_eq!(f.count(), 1);
    }

    #[test]
    fn dispatch_racing_stop_or_takeover_is_linearized_and_never_fires_twice() {
        for i in 0..16 {
            let stop = i % 2 == 0;
            let mut f = Fixture::new(100 + i);
            let mut obs = f.observe(&InputAction::Focus);
            let mut replay = f.observe(&InputAction::Focus);
            let grant = f
                .operator
                .approve_dispatch(&obs, ApprovalLevel::Standard)
                .unwrap();
            let again = f
                .operator
                .approve_dispatch(&replay, ApprovalLevel::Standard)
                .unwrap();
            let barrier = Arc::new(Barrier::new(2));
            let go = barrier.clone();
            let outcome = thread::scope(|scope| {
                let operator = &f.operator;
                scope.spawn(move || {
                    go.wait();
                    if stop {
                        operator.emergency_stop().stop();
                    } else {
                        operator.take_over().unwrap();
                    }
                });
                barrier.wait();
                f.controller
                    .dispatch(&f.lease, &mut obs, Some(grant), &f.cancel)
                    .outcome
            });
            let stopped = Denied(if stop {
                Error::EmergencyStopped
            } else {
                Error::HumanTakeover
            });
            assert!(outcome == Applied || outcome == stopped);
            assert_eq!(
                f.controller
                    .dispatch(&f.lease, &mut replay, Some(again), &f.cancel)
                    .outcome,
                stopped
            );
            if stop {
                reaped(f.pid);
                f.operator.reset_emergency_stop().unwrap();
                f.lease = f.controller.acquire_lease().unwrap();
                assert!(matches!(
                    f.controller
                        .observe(&f.lease, &InputAction::Focus, &f.cancel),
                    Err(Error::EmergencyStopped | Error::WindowUnavailable)
                ));
            } else {
                f.operator.resume().unwrap();
                f.lease = f.controller.acquire_lease().unwrap();
                assert_eq!(f.count(), usize::from(outcome == Applied));
            }
        }
    }

    #[test]
    fn hanging_child_is_killed_and_reaped_on_timeout_and_drop() {
        for timeout in [false, true] {
            let backend =
                HelperProcessBackend::simulated_adapter(123, 12, Duration::from_millis(150))
                    .unwrap();
            let pid = Pid::from_raw(backend.process_id().unwrap() as i32).unwrap();
            kill_process(pid, Signal::STOP).unwrap();
            if timeout {
                assert_eq!(backend.discover(), Err(Error::HelperTimeout));
                assert_eq!(backend.process_id(), None);
                reaped(pid);
            }
            drop(backend);
            reaped(pid);
        }
    }

    #[test]
    fn cancellation_interrupts_an_inflight_discovery_and_reaps_before_return() {
        let f = Fixture::new(13);
        kill_process(f.pid, Signal::STOP).unwrap();
        let token = f.cancel.clone();
        let start = Instant::now();
        let cancel = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            token.cancel();
        });
        let result = f
            .controller
            .observe(&f.lease, &InputAction::Focus, &f.cancel);
        cancel.join().unwrap();
        assert!(matches!(result, Err(Error::Cancelled)));
        assert!(start.elapsed() < Duration::from_secs(2));
        reaped(f.pid);
    }

    #[test]
    fn bad_subprocess_replies_retire_the_session_and_reap_the_child() {
        for bad in [
            b"{\n".to_vec(),
            vec![b'x'; MAX_FRAME_BYTES],
            frame(json!({"version":1,"id":99,"response":{"op":"error","code":"BackendDisabled"}})),
        ] {
            let backend =
                HelperProcessBackend::simulated_adapter(123, 14, Duration::from_secs(3)).unwrap();
            let pid = Pid::from_raw(backend.process_id().unwrap() as i32).unwrap();
            kill_process(pid, Signal::STOP).unwrap();
            // Fault injection into the real stdout pipe while its producer is suspended.
            let mut output = OpenOptions::new()
                .write(true)
                .open(format!("/proc/{}/fd/1", pid.as_raw_nonzero()))
                .unwrap();
            let writer = thread::spawn(move || output.write_all(&bad));
            assert_eq!(backend.discover(), Err(Error::HelperProtocol));
            writer.join().unwrap().unwrap();
            assert_eq!(backend.discover(), Err(Error::WindowUnavailable));
            reaped(pid);
        }
    }
}
