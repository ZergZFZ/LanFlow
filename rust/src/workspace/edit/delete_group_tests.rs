use super::*;

fn fixture() -> Workspace {
    Workspace::from_bytes(br#"{
        "RootExtra":{"A":1,"a":2},"Groups":[
            {"Name":"Frequency","SortMode":"frequency","Items":[
                {"Name":"stored first","Path":"C:/R4/missing.exe","UseCount":1},
                {"Name":"stored second.lnk","Path":"D:/R4/missing.lnk","UseCount":80,
                 "Icon":"icons/keep.png","HotKey":"F3","Extra":{"X":1,"x":2}},
                {"Name":"unavailable","IsEnabled":false,"Kind":"command",
                 "Command":"example","Extra":[true,null]}]},
            {"Name":"Middle","Items":[{"Name":"middle","Path":"C:/middle"}]},
            {"Name":"Manual","Collapsed":true,"ITEMS":[
                {"Name":"manual","Path":"C:/manual","UseCount":60,"Other":42}]}
        ]
    }"#, Path::new(".")).unwrap()
}

fn delete(data: &Workspace, group: usize, disposition: GroupDisposition)
    -> Result<(Workspace, Option<usize>), String>
{
    data.edited(Edit::DeleteGroup { group, disposition })
}

fn names(data: &Workspace) -> Vec<&str> {
    data.items.iter().map(|item| item.name.as_str()).collect()
}

#[test]
fn moving_to_a_later_group_adjusts_selection_and_appends_complete_records_in_stored_order() {
    let original = fixture();
    assert_eq!(&names(&original)[..3], ["stored second", "stored first", "unavailable"]);
    let untouched = original.copy_document().unwrap();
    let (after, selected) = delete(&original, 0, GroupDisposition::MoveTo(2)).unwrap();
    assert_eq!(selected, Some(1));
    assert_eq!(after.groups, ["Middle", "Manual"]);
    assert_eq!(names(&after), ["middle", "manual", "stored first", "stored second", "unavailable"]);
    assert!(!after.items[4].enabled);

    let mut expected = untouched.clone();
    let groups = expected["Groups"].as_array_mut().unwrap();
    let source = groups.remove(0);
    groups[1]["ITEMS"].as_array_mut().unwrap()
        .extend(source["Items"].as_array().unwrap().iter().cloned());
    assert_eq!(after.document, Some(expected));
    assert_eq!(original.document, Some(untouched));

    let restored = Workspace::from_bytes(&after.to_bytes().unwrap(), Path::new(".")).unwrap();
    assert_eq!(names(&restored), names(&after));
    assert_eq!(restored.items[3].icon, original.items[0].icon);
}

#[test]
fn moving_to_an_earlier_group_preserves_its_frequency_sorting() {
    let original = fixture();
    let (after, selected) = delete(&original, 2, GroupDisposition::MoveTo(0)).unwrap();
    assert_eq!(selected, Some(0));
    assert_eq!(after.groups, ["Frequency", "Middle"]);
    assert!(!after.can_reorder(0));
    assert_eq!(names(&after), ["stored second", "manual", "stored first", "unavailable", "middle"]);
    let raw = after.document.unwrap();
    let group = &raw["Groups"][0];
    assert_eq!(group["SortMode"], "frequency");
    assert_eq!(group["Items"][0]["Name"], "stored first");
    assert_eq!(group["Items"][3]["UseCount"], 60);
}

#[test]
fn moving_to_a_new_group_appends_it_and_works_when_source_is_the_only_group() {
    let original = fixture();
    let (after, selected) = delete(&original, 0, GroupDisposition::MoveToNew("  Archive  ".into())).unwrap();
    assert_eq!(selected, Some(2));
    assert_eq!(after.groups, ["Middle", "Manual", "Archive"]);
    assert!(after.can_reorder(2));
    let raw = after.document.unwrap();
    let original_raw = original.document.unwrap();
    assert_eq!(raw["Groups"][2], json!({"name": "Archive", "items": original_raw["Groups"][0]["Items"]}));

    let single = Workspace::from_bytes(br#"{"groups":[{"name":"Only","items":[{}]}]}"#, Path::new(".")).unwrap();
    let (after, selected) = delete(&single, 0, GroupDisposition::MoveToNew("Replacement".into())).unwrap();
    assert_eq!(selected, Some(0));
    assert_eq!(after.groups, ["Replacement"]);
    assert_eq!(after.document.unwrap()["groups"][0]["items"], json!([{}]));
}

#[test]
fn explicitly_removing_items_uses_neighbor_fallback_and_never_changes_files() {
    let original = fixture();
    let expected = original.copy_document().unwrap();
    for (group, selected) in [(0, Some(0)), (1, Some(1)), (2, Some(1))] {
        let (after, actual_selected) = delete(&original, group, GroupDisposition::RemoveItems).unwrap();
        assert_eq!(actual_selected, selected);
        let mut remaining = expected.clone();
        remaining["Groups"].as_array_mut().unwrap().remove(group);
        assert_eq!(after.document, Some(remaining));
    }

    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("untouched.txt");
    let source = temp.path().join("config.json");
    std::fs::write(&target, b"untouched").unwrap();
    let bytes = serde_json::to_vec(&json!({"groups": [{"items": [{"path": target}]}]})).unwrap();
    std::fs::write(&source, &bytes).unwrap();
    let single = Workspace::load(Some(&source)).unwrap();
    let (empty, selected) = delete(&single, 0, GroupDisposition::RemoveItems).unwrap();
    assert_eq!(selected, None);
    assert!(empty.groups.is_empty());
    assert!(empty.items.is_empty());
    assert_eq!(std::fs::read(&source).unwrap(), bytes);
    assert_eq!(std::fs::read(&target).unwrap(), b"untouched");
}

#[test]
fn normalized_path_conflicts_reject_the_whole_move_even_into_a_new_group() {
    let data = Workspace::from_bytes(br#"{"groups":[
        {"items":[{"path":"C:/unique"},{"path":"C:/Shared/"}]},
        {"items":[{"path":"c:\\SHARED"}]},
        {"items":[{"path":"D:/Internal"},{"path":"d:\\INTERNAL\\"}]},
        {"items":[]}
    ]}"#, Path::new(".")).unwrap();
    let before = data.to_bytes().unwrap();
    let conflict = data.edited(Edit::BatchMove { ids: vec![0, 1], group: 1 }).unwrap_err();
    for (group, disposition) in [
        (0, GroupDisposition::MoveTo(1)),
        (2, GroupDisposition::MoveTo(3)),
        (2, GroupDisposition::MoveToNew("Fresh".into())),
    ] {
        assert_eq!(delete(&data, group, disposition).unwrap_err(), conflict);
        assert_eq!(data.to_bytes().unwrap(), before);
    }
    assert!(delete(&data, 2, GroupDisposition::RemoveItems).is_ok());
}

#[test]
fn pathless_source_and_destination_records_are_all_preserved() {
    let original = Workspace::from_bytes(br#"{"Groups":[
        {"Name":"Source","Items":[
            {"Name":"command","Kind":"command","Command":"first","Extra":1},
            {"Name":"empty","Path":"","IsEnabled":false},
            {"Name":"blank","Path":" \t ","IsEnabled":false},
            {"Name":"another blank","Path":" \t ","Extra":{"keep":true}}]},
        {"Name":"Destination","Items":[
            {"Name":"command","Kind":"command","Command":"second"},
            {"Name":"blank","Path":" \t ","IsEnabled":false}]}
    ]}"#, Path::new(".")).unwrap();
    let raw = original.copy_document().unwrap();
    let source = raw["Groups"][0]["Items"].as_array().unwrap();
    let mut expected = raw["Groups"][1].clone();
    expected["Items"].as_array_mut().unwrap().extend(source.iter().cloned());

    let (after, index) = delete(&original, 0, GroupDisposition::MoveTo(1)).unwrap();
    assert_eq!(index, Some(0));
    assert_eq!(after.document, Some(json!({"Groups":[expected]})));
    assert_eq!(after.items.len(), 6);
    assert!(after.items.iter().all(|item| !item.enabled));

    let (after, index) = delete(&original, 0, GroupDisposition::MoveToNew("Archive".into())).unwrap();
    assert_eq!(index, Some(1));
    assert_eq!(after.document.unwrap()["Groups"][1]["items"], json!(source));
    assert!(original.edited(Edit::BatchMove { ids: vec![0], group: 1 }).is_err());
    assert_eq!(original.document, Some(raw));
}

#[test]
fn rejects_invalid_indices_empty_sources_and_the_same_names_as_add_group() {
    let original = fixture();
    let (data, _) = original.edited(Edit::AddGroup("Empty".into())).unwrap();
    let before = data.to_bytes().unwrap();
    for (group, disposition) in [
        (4, GroupDisposition::RemoveItems),
        (0, GroupDisposition::MoveTo(usize::MAX)),
        (0, GroupDisposition::MoveTo(0)),
        (3, GroupDisposition::RemoveItems),
        (3, GroupDisposition::MoveTo(0)),
        (3, GroupDisposition::MoveToNew("Fresh".into())),
    ] {
        assert!(delete(&data, group, disposition).is_err());
    }
    for name in ["  ", "bad\tname", " manual ", "FREQUENCY"] {
        let add_err = data.edited(Edit::AddGroup(name.into())).unwrap_err();
        assert_eq!(delete(&data, 0, GroupDisposition::MoveToNew(name.into())).unwrap_err(), add_err);
    }
    assert!(data.edited(Edit::RemoveGroup(0)).is_err());
    assert!(data.edited(Edit::RemoveGroup(3)).is_ok());
    assert!(delete(&Workspace::demo(1), 0, GroupDisposition::RemoveItems).is_err());
    assert_eq!(data.to_bytes().unwrap(), before);
}
