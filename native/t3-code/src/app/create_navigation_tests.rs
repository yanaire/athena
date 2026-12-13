use super::{App, Job, Reply, json};

fn completion(job: Job, serial: u64, generation: u64, success: bool) -> Reply {
    Reply {
        job,
        generation,
        serial,
        result: if success {
            Ok(json!({"threadId":"created","projection":{"thread":{"projectId":"p"}}}))
        } else {
            Err("declined".into())
        },
    }
}

#[test]
fn archive_visits_supersede_only_already_issued_creates_even_after_returning() {
    for success in [false, true] {
        let reply = completion(Job::Create, 7, 1, success);
        // Normal creation, including an explicit request from the archive itself.
        assert!(!App::superseded(&reply, 1, 0));
        assert!(!App::superseded(&reply, 1, 6));
        // Archive click immediately after launch, after another read, or back again.
        for barrier in [7, 8, 10] {
            assert!(App::superseded(&reply, 1, barrier));
            let newer = completion(Job::Create, barrier + 1, 1, success);
            assert!(!App::superseded(&newer, 1, barrier));
        }
        // Switching threads A -> B -> A still invalidates the old operation.
        assert!(App::superseded(&reply, 3, 0));
    }
}

#[test]
fn archive_navigation_does_not_invalidate_other_operations_on_the_same_thread() {
    for job in [Job::Thread, Job::Shell, Job::Mutate, Job::Attachment] {
        let reply = completion(job, 7, 1, true);
        assert!(!App::superseded(&reply, 1, 10));
        assert!(App::superseded(&reply, 3, 10));
    }
    for job in [Job::Config, Job::Open] {
        assert!(!App::superseded(&completion(job, 7, 1, true), 3, 10));
    }
}
