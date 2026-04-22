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
