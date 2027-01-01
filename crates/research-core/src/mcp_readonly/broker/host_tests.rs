//! Synthetic Core only. No process, OS dialog, transport or verified launcher.
use super::*;
use super::super::tests::fixture;

fn bound_owner<'a>(core: &'a Core, scope: &mut Selection, lease: &Lease) -> Owner<'a> {
    scope.identity.generation = lease.generation;
    Owner { core, identity: scope.identity.clone(), invalid: lease.invalid.clone(),
        consumed: AtomicBool::new(false) }
}

#[test]
fn mcp_native_selection_preview_and_single_receipt() {
    let (_dir, core, mut scope) = fixture();
    let core = Arc::new(core);
    let gate = McpGate::default();
    let lease = gate.reserve(&core).unwrap();
    assert!(gate.reserve(&core).is_err());
    let owner = bound_owner(&core, &mut scope, &lease);
    let pick = Pick { project:scope.projects[0].id.clone(), name:true,
        papers:vec![(scope.papers[0].id.clone(),false)], status:false, triage:false };
    let mut n = 0;
    let selected = select(&core,owner.identity.clone(),pick,|| { n += 1; Ok(format!("{n:022}")) }).unwrap();
    let review = native::Review::prepare(&owner,selected).unwrap();
    let rx = gate.enqueue(&core,&lease,&review,42).unwrap();
    let question = gate.take_review(&core).unwrap();
    assert!(gate.take_review(&core).is_none());
    assert!(question.message().contains("共享项目名：「合成研究甲」"));
    assert!(question.message().contains("项目状态：不共享"));
    assert!(question.message().contains("题名：不共享"));
    for hidden in ["贝叶斯模型比较", "Inbox", "PRIVATE_", "ITEM1", "synthetic-demo"] {
        assert!(!question.message().contains(hidden));
    }
    question.allow_once(&core);
    let receipt = rx.try_recv().unwrap();
    assert!(rx.try_recv().is_err());
    assert!(!receipt.matches(&owner,&Arc::new(())));
    let proof = review.finish(receipt).unwrap();
    assert!(owner.consumed.load(Ordering::SeqCst));
    assert!(native::Review::prepare(&owner,scope).is_err());
    let mut session = BoundSession::open(proof,20).unwrap();
    gate.revoke();
    assert!(!session.valid(&owner,21));
}

#[test]
fn mcp_native_dismiss_revoke_and_wrong_core_never_return_consent() {
    for change in 0..3 {
        let (_dir, core, mut scope) = fixture();
        let core = Arc::new(core);
        let gate = McpGate::default();
        let lease = gate.reserve(&core).unwrap();
        let owner = bound_owner(&core,&mut scope,&lease);
        let review = native::Review::prepare(&owner,scope).unwrap();
        let rx = gate.enqueue(&core,&lease,&review,42).unwrap();
        let question = gate.take_review(&core).unwrap();
        match change {
            0 => drop(question),
            1 => { gate.revoke(); question.allow_once(&core); }
            _ => { let (_other_dir, other, _) = fixture(); question.allow_once(&Arc::new(other)); }
        }
        assert!(rx.try_recv().is_err());
        assert!(!lease.live(&core));
    }
}

#[test]
fn mcp_native_retirement_drops_unclaimed_preview_and_preserves_successor() {
    let (_dir, core, mut scope) = fixture();
    let core = Arc::new(core);
    let gate = McpGate::default();
    let lease = gate.reserve(&core).unwrap();
    let owner = bound_owner(&core,&mut scope,&lease);
    let review = native::Review::prepare(&owner,scope).unwrap();
    let rx = gate.enqueue(&core,&lease,&review,42).unwrap();
    gate.retire(&lease);
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
    assert!(gate.0.lock().unwrap().current.is_none());
    let next = gate.reserve(&core).unwrap();
    gate.retire(&lease);
    assert!(next.live(&core));
    assert!(gate.reserve(&core).is_err());
}

#[test]
fn mcp_native_revoke_after_callback_prevents_finish() {
    let (_dir, core, mut scope) = fixture();
    let core = Arc::new(core);
    let gate = McpGate::default();
    let lease = gate.reserve(&core).unwrap();
    let owner = bound_owner(&core,&mut scope,&lease);
    let review = native::Review::prepare(&owner,scope).unwrap();
    let rx = gate.enqueue(&core,&lease,&review,42).unwrap();
    gate.take_review(&core).unwrap().allow_once(&core);
    let receipt = rx.try_recv().unwrap();
    gate.revoke();
    assert!(review.finish(receipt).is_err());
}
