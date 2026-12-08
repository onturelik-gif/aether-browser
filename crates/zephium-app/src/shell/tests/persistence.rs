use super::*;

#[test]
fn url_churn_costs_one_snapshot_that_reaches_the_store_within_two_seconds() {
    let store = Arc::new(FakeStore::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = spawn(
        Arc::new(FakeEngine::default()),
        store.clone(),
        Arc::new(ImmediateAllowAllCompiler),
        Box::new(|_| {}),
        Arc::new(FakeChrome),
        Box::new(move |projection| {
            let _ = tx.send(projection);
        }),
    )
    .expect("spawn test shell");
    assert!(handle.dispatch(Command::SetWindowSize(Size::new(1200.0, 800.0))));
    assert!(handle.dispatch(Command::Bootstrap));
    let state = std::iter::from_fn(|| rx.recv_timeout(std::time::Duration::from_secs(2)).ok())
        .find_map(|projection| match projection {
            Projection::Items(state) => Some(state),
            _ => None,
        })
        .expect("bootstrap snapshot");
    let id = ItemId::parse(state.active.as_deref().unwrap()).unwrap();
    // First-run bootstrap durably registers the chrome-visible profile before
    // profile-scoped services can observe it. This test measures only the
    // subsequent URL-churn cadence.
    let first_run_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !store.events.lock().unwrap().contains(&"save") {
        assert!(
            std::time::Instant::now() < first_run_deadline,
            "first-run profile registration did not settle"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    store.events.lock().unwrap().clear();

    let started = std::time::Instant::now();
    for value in 0..100 {
        assert!(handle.dispatch(Command::Engine(EngineEvent::UrlChanged {
            id,
            url: format!("https://example.test/{value}"),
        })));
    }
    std::thread::sleep(PERSIST_DEBOUNCE + std::time::Duration::from_millis(150));
    assert!(
        !store.events.lock().unwrap().contains(&"save"),
        "a committed address waits out its delay before the snapshot"
    );
    let deadline = started + std::time::Duration::from_secs(2);
    while !store.events.lock().unwrap().contains(&"save") {
        assert!(
            std::time::Instant::now() < deadline,
            "a committed address must reach the store within about two seconds"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(PERSIST_DEBOUNCE);
    assert_eq!(
        store
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| **event == "save")
            .count(),
        1,
        "one hundred address changes must construct one snapshot"
    );
    let saved = store.saved.lock().unwrap().clone().unwrap();
    assert!(saved.items.iter().any(|item| {
        item.id == id
            && matches!(
                &item.kind,
                PersistedKind::Tab { url, .. }
                    if url == "https://example.test/99"
            )
    }));
}

#[test]
fn grouped_link_opens_share_the_scheduled_session_snapshot() {
    let store = Arc::new(FakeStore::default());
    let (mut shell, _, screen) = setup_with(store.clone());
    shell.handle(Command::Bootstrap);
    let source = active_id(&screen);
    navigate_and_commit(&mut shell, source, "http://localhost/source");
    shell.self_queue = Some(CommandQueue::new());
    store.events.lock().unwrap().clear();
    for i in 0..10 {
        let url = format!("http://localhost/page/{i}");
        shell.open_linked_tab(source, &url);
        commit_url(&mut shell, active_id(&screen), &url);
    }
    assert!(!store.events.lock().unwrap().contains(&"save"));
    assert!(shell.persistence.persist_first_dirty.is_some());
    shell.persist();
    let saved = store.saved.lock().unwrap();
    let items = &saved.as_ref().unwrap().items;
    let group = shell.items.get(source).unwrap().parent.unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|item| item.parent == Some(group))
            .count(),
        11
    );
}

#[test]
fn a_committed_address_arms_one_deadline_and_structure_preempts_it() {
    let (mut shell, _engine, screen) = setup();
    shell.handle(Command::Bootstrap);
    let queue = CommandQueue::new();
    shell.self_queue = Some(queue.clone());
    let id = active_id(&screen);
    let deadline = || {
        queue
            .inner
            .timer_state
            .lock()
            .unwrap()
            .persist_deadline
            .unwrap()
    };

    let started = std::time::Instant::now();
    shell.handle(Command::Engine(EngineEvent::UrlChanged {
        id,
        url: "https://churn.example/0".into(),
    }));
    let armed = deadline();
    assert!(armed >= started + URL_CHECKPOINT_DELAY);
    assert!(armed <= std::time::Instant::now() + URL_CHECKPOINT_DELAY);
    for value in 1..100 {
        shell.handle(Command::Engine(EngineEvent::UrlChanged {
            id,
            url: format!("https://churn.example/{value}"),
        }));
    }
    assert_eq!(deadline(), armed, "later changes ride the armed snapshot");

    let structural_started = std::time::Instant::now();
    shell.schedule_persist();
    let structural = deadline();
    assert!(structural < armed);
    assert!(structural <= structural_started + PERSIST_MAX_AGE);
}

#[test]
fn tab_groups_persist_metadata_order_membership_spaces_and_restore_without_reset() {
    let store = Arc::new(FakeStore::default());
    let (mut shell, _engine, _screen) = setup_with(store.clone());
    shell.handle(Command::Bootstrap);
    // Ensure startup preference is "continue where I left off" (restore).
    shell.tab_preferences.start_with_new_tab = false;

    let profile = shell.windows.focused().unwrap().profile;
    let space1 = shell.windows.focused().unwrap().space;
    let today1 = Placement::Space {
        space: space1,
        section: SpaceSection::Today,
    };

    // Create 3 web tabs in Space 1.
    let t1 = ItemId::generate();
    let t2 = ItemId::generate();
    let t3 = ItemId::generate();
    for (id, url, title) in [
        (t1, "https://one.example/", "One"),
        (t2, "https://two.example/", "Two"),
        (t3, "https://three.example/", "Three"),
    ] {
        assert!(shell
            .items
            .insert_unloaded_tab(id, today1, url::Url::parse(url).unwrap(), title));
    }
    shell.commit(Vec::new());
    store.events.lock().unwrap().clear();

    // 1. Create Group A with t1 -> must persist immediately.
    let res = shell.handle_operation(Command::Run(format!("tab.groupNew={t1}")));
    assert!(matches!(
        res.outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    assert!(store.events.lock().unwrap().contains(&"save"));
    let group_a = shell.items.get(t1).unwrap().parent.expect("t1 in group A");

    // 2. Rename Group A, change color to 3, add t2 before t1, collapse Group A.
    store.events.lock().unwrap().clear();
    assert!(matches!(
        shell
            .handle_operation(Command::Run(format!("group.rename={group_a}|İş")))
            .outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    assert!(store.events.lock().unwrap().contains(&"save"));

    store.events.lock().unwrap().clear();
    assert!(matches!(
        shell
            .handle_operation(Command::Run(format!("group.color={group_a}|3")))
            .outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    assert!(store.events.lock().unwrap().contains(&"save"));

    store.events.lock().unwrap().clear();
    assert!(matches!(
        shell
            .handle_operation(Command::Run(format!("tab.groupAdd={t2}|{group_a}|{t1}")))
            .outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    assert!(store.events.lock().unwrap().contains(&"save"));

    store.events.lock().unwrap().clear();
    assert!(matches!(
        shell
            .handle_operation(Command::Run(format!("group.collapsed={group_a}|true")))
            .outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    assert!(store.events.lock().unwrap().contains(&"save"));

    // 3. Create Group B with t3, rename to "Araştırma", color 5, then reorder Group B before Group A.
    assert!(matches!(
        shell
            .handle_operation(Command::Run(format!("tab.groupNew={t3}")))
            .outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    let group_b = shell.items.get(t3).unwrap().parent.expect("t3 in group B");
    assert!(matches!(
        shell
            .handle_operation(Command::Run(format!("group.rename={group_b}|Araştırma")))
            .outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    assert!(matches!(
        shell
            .handle_operation(Command::Run(format!("group.color={group_b}|5")))
            .outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    store.events.lock().unwrap().clear();
    assert!(matches!(
        shell
            .handle_operation(Command::Run(format!("group.move={group_b}|{group_a}")))
            .outcome,
        zephium_ipc::OperationOutcome::Applied | zephium_ipc::OperationOutcome::Deferred
    ));
    assert!(store.events.lock().unwrap().contains(&"save"));

    // 4. Create Space 2 in same profile with its own group so spaces never mix.
    let space2 = SpaceId::generate();
    assert!(shell.spaces.insert(zephium_core::spaces::Space {
        id: space2,
        profile,
        name: "Space 2".into(),
        look: Default::default(),
    }));
    let today2 = Placement::Space {
        space: space2,
        section: SpaceSection::Today,
    };
    let s2_t1 = ItemId::generate();
    assert!(shell.items.insert_unloaded_tab(
        s2_t1,
        today2,
        url::Url::parse("https://space2.example/").unwrap(),
        "Space 2 Tab"
    ));
    let s2_group = ItemId::generate();
    assert!(shell
        .items
        .insert_folder_at(s2_group, today2, "Kişisel".into(), Some(1), false, None,));
    assert!(shell.items.move_tab_to_folder(s2_t1, s2_group, None));

    // 5. Create Özel Alan (vault) profile with a group and tab -> preserved when vault.keep-tabs != "false".
    let vault_profile = ProfileId::generate();
    assert!(shell.profiles.insert(zephium_core::profiles::Profile {
        id: vault_profile,
        name: "Özel Alan".into(),
        kind: zephium_core::profiles::ProfileKind::Named,
    }));
    let vault_space = SpaceId::generate();
    assert!(shell.spaces.insert(zephium_core::spaces::Space {
        id: vault_space,
        profile: vault_profile,
        name: "Özel Alan".into(),
        look: Default::default(),
    }));
    let vault_today = Placement::Space {
        space: vault_space,
        section: SpaceSection::Today,
    };
    let vault_group = ItemId::generate();
    let vault_tab = ItemId::generate();
    assert!(shell.items.insert_folder_at(
        vault_group,
        vault_today,
        "Özel Grup".into(),
        Some(4),
        true,
        None,
    ));
    assert!(shell.items.insert_unloaded_tab(
        vault_tab,
        vault_today,
        url::Url::parse("https://vault.example/").unwrap(),
        "Vault"
    ));
    assert!(shell.items.move_tab_to_folder(vault_tab, vault_group, None));

    // 6. Create Incognito profile with a group and tab -> must NEVER persist.
    let incognito_profile = ProfileId::generate();
    assert!(shell.profiles.insert(zephium_core::profiles::Profile {
        id: incognito_profile,
        name: "Incognito".into(),
        kind: zephium_core::profiles::ProfileKind::Incognito,
    }));
    let incognito_space = SpaceId::generate();
    assert!(shell.spaces.insert(zephium_core::spaces::Space {
        id: incognito_space,
        profile: incognito_profile,
        name: "Private".into(),
        look: Default::default(),
    }));
    let incognito_today = Placement::Space {
        space: incognito_space,
        section: SpaceSection::Today,
    };
    let incognito_group = ItemId::generate();
    let incognito_tab = ItemId::generate();
    assert!(shell.items.insert_folder_at(
        incognito_group,
        incognito_today,
        "Gizli".into(),
        Some(2),
        false,
        None,
    ));
    assert!(shell.items.insert_unloaded_tab(
        incognito_tab,
        incognito_today,
        url::Url::parse("https://incognito.example/").unwrap(),
        "Incognito"
    ));
    assert!(shell
        .items
        .move_tab_to_folder(incognito_tab, incognito_group, None));

    // Simulate force-kill right after persist (no graceful shutdown).
    shell.persist();
    let saved_snapshot = store
        .saved
        .lock()
        .unwrap()
        .clone()
        .expect("saved session snapshot");

    // Verify Vault group and tab ARE saved by default, while Incognito is NEVER saved.
    assert!(
        saved_snapshot.items.iter().any(|i| i.id == vault_group),
        "Özel Alan groups must be preserved when vault.keep-tabs is enabled"
    );
    assert!(
        saved_snapshot.items.iter().any(|i| i.id == vault_tab),
        "Özel Alan tabs must be preserved when vault.keep-tabs is enabled"
    );
    assert!(
        !saved_snapshot
            .items
            .iter()
            .any(|i| i.id == incognito_group || i.id == incognito_tab),
        "Incognito groups and tabs must never be persisted"
    );

    // Verify JSON round-trip (same path as SQLite store).
    let encoded = serde_json::to_string(&saved_snapshot).unwrap();
    let decoded: SessionState = serde_json::from_str(&encoded).unwrap();

    // Bootstrap a fresh Shell from the decoded snapshot (simulating restart).
    let store2 = Arc::new(FakeStore::default());
    *store2.saved.lock().unwrap() = Some(decoded);
    let (mut shell2, _engine2, _screen2) = setup_with(store2.clone());
    shell2.tab_preferences.start_with_new_tab = false;
    shell2.handle(Command::Bootstrap);

    // Simulate tab loading events right after startup: must not reset group membership.
    shell2.handle(Command::Engine(EngineEvent::UrlChanged {
        id: t2,
        url: "https://two.example/loaded".into(),
    }));
    shell2.handle(Command::Engine(EngineEvent::TitleChanged {
        id: t2,
        title: "Two Loaded".into(),
    }));

    // Verify Space 1 group order: Group B ("Araştırma") comes before Group A ("İş").
    let roots1: Vec<ItemId> = shell2
        .items
        .roots(today1)
        .iter()
        .copied()
        .filter(|id| *id == group_a || *id == group_b)
        .collect();
    assert_eq!(roots1, vec![group_b, group_a]);

    // Verify Group A metadata and child order [t2, t1].
    match &shell2.items.get(group_a).unwrap().kind {
        zephium_core::item::ItemKind::Folder {
            name,
            color,
            collapsed,
        } => {
            assert_eq!(name, "İş");
            assert_eq!(*color, Some(3));
            assert!(*collapsed);
        }
        _ => panic!("expected group A to be a folder"),
    }
    assert_eq!(shell2.items.children(group_a), &[t2, t1]);
    assert_eq!(shell2.items.get(t2).unwrap().parent, Some(group_a));
    assert_eq!(shell2.items.get(t1).unwrap().parent, Some(group_a));

    // Verify Group B metadata and child order [t3].
    match &shell2.items.get(group_b).unwrap().kind {
        zephium_core::item::ItemKind::Folder {
            name,
            color,
            collapsed,
        } => {
            assert_eq!(name, "Araştırma");
            assert_eq!(*color, Some(5));
            assert!(!*collapsed);
        }
        _ => panic!("expected group B to be a folder"),
    }
    assert_eq!(shell2.items.children(group_b), &[t3]);

    // Verify Space 2 group is isolated in Space 2, Vault is preserved, and Incognito is absent.
    assert_eq!(shell2.items.roots(today2), &[s2_group]);
    assert_eq!(shell2.items.children(s2_group), &[s2_t1]);
    assert_eq!(shell2.items.roots(vault_today), &[vault_group]);
    assert_eq!(shell2.items.children(vault_group), &[vault_tab]);
    assert!(shell2.items.get(incognito_group).is_none());
    assert!(shell2.items.get(incognito_tab).is_none());
}
