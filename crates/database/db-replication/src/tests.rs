use crate::ReplicaGroup;

#[test]
fn requires_quorum_for_append() {
    let mut group = ReplicaGroup::new(1, 3);
    group.set_health(2, false);
    group.set_health(3, false);
    assert!(group.append(vec![1]).is_err());
}

#[test]
fn exposes_quorum_health_without_appending() {
    let mut group = ReplicaGroup::new(1, 3);
    group.set_health(3, false);

    assert_eq!(group.quorum_size(), 2);
    assert_eq!(group.healthy_replica_count(), 2);
    group.ensure_quorum().expect("quorum should still be available");
    assert_eq!(group.log_len(), 0);
}

#[test]
fn append_advances_commit_and_apply_indexes() {
    let mut group = ReplicaGroup::new(1, 3);
    let entry = group.append(vec![1]).expect("append");
    assert_eq!(entry.index, 1);
    assert_eq!(group.term(), 1);
    assert_eq!(group.commit_index(), 1);
    assert_eq!(group.applied_index(), 1);
}

#[test]
fn promotion_requires_healthy_quorum_member() {
    let mut group = ReplicaGroup::new(1, 3);
    group.promote_leader(2).expect("promote healthy follower");
    assert_eq!(group.leader_id(), 2);
    assert_eq!(group.term(), 2);

    group.set_health(1, false);
    group.set_health(3, false);
    assert!(group.promote_leader(3).is_err());
}
