use super::*;
use crate::attachment_tests::{fixture, Fixture};
use image::{DynamicImage, RgbImage, RgbaImage};
use rusqlite::{types::Value as SqlValue, OpenFlags};

fn image_bytes(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let image = if format == ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(RgbImage::from_pixel(
            width,
            height,
            image::Rgb([20, 40, 80]),
        ))
    } else {
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([20, 40, 80, 255]),
        ))
    };
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

fn seed_run(core: &Core, run_id: &str, papers: Value, figures: Value) -> Value {
    let stamp = now();
    let run = json!({"formatVersion":1,"id":run_id,"workspaceId":crate::workspace_id(&core.root),
        "requestFingerprint":hash(b"synthetic-journal-club"),"revision":1,"state":"completed",
        "papers":papers,"figures":figures,"selections":[],"assetsReady":true,"issues":[],
        "request":{"focus":"Synthetic reading only"},"report":{"preservedText":"Keep the existing report $x=5$."},
        "createdAt":stamp,"updatedAt":stamp});
    core.db.lock().unwrap().execute("INSERT INTO journal_club_runs(id,workspace_id,request_fingerprint,revision,state,data,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![run_id,run["workspaceId"].as_str().unwrap(),text(&run,"requestFingerprint"),1,"completed",run.to_string(),stamp,stamp]).unwrap();
    run
}

fn saved_asset(core: &Core, run_id: &str, bytes: &[u8]) -> Value {
    let info = decode_image(bytes).unwrap();
    let (data, tree) = core.prepare_image(run_id, bytes, &info).unwrap();
    core.register_image(&core.db.lock().unwrap(), &data, &tree)
        .unwrap()
}

fn read_asset(core: &Core, run_id: &str, asset: &Value) -> CoreResult<Value> {
    core.call(
        "journal-club.asset.read",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":run_id,"assetId":asset["id"]}),
    )
}

fn synthetic_loaded(root: &Path, blocks: Value) -> crate::mineru::Loaded {
    crate::mineru::Loaded {
        resolution: json!({"paperId":"paper-one","attachmentKey":"ATTACHA1","contentVerification":"sha256-verified","sourceContentSha256":hash(b"synthetic-pdf")}),
        dir: root.into(),
        markdown_path: root.join("full.md"),
        markdown: String::new(),
        manifest: json!({}),
        content: blocks,
        fingerprint: hash(b"synthetic-parser"),
        sections: vec![json!({"heading":"Methods","sectionId":"methods"})],
        issues: vec![],
    }
}

fn figure_fixture() -> (Fixture, Value) {
    let f = fixture();
    let cache = f.caches.join("101");
    fs::create_dir(cache.join("images")).unwrap();
    fs::write(
        cache.join("images/original.png"),
        image_bytes(40, 30, ImageFormat::Png),
    )
    .unwrap();
    fs::write(
        cache.join("images/original.jpg"),
        image_bytes(32, 24, ImageFormat::Jpeg),
    )
    .unwrap();
    let content = cache.join("content_list.json");
    let mut blocks: Value = serde_json::from_slice(&fs::read(&content).unwrap()).unwrap();
    blocks.as_array_mut().unwrap().extend([
        json!({"type":"image","image_caption":["Fig. 2. Original synthetic figure"],"img_path":"images/original.png","page_idx":2}),
        json!({"type":"chart","chart_caption":["Figure 3. Original synthetic chart"],"img_path":"images/original.jpg","page_idx":1}),
        json!({"type":"table","table_caption":["Table 1. Missing synthetic table"],"img_path":"images/missing.png","page_idx":0})
    ]);
    fs::write(content, blocks.to_string()).unwrap();
    f.core.mineru_invalidate();
    let figures = f
        .core
        .journal_club_figure_candidates(
            &json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]),
        )
        .unwrap()["candidates"]
        .clone();
    (f, figures)
}

fn crop_request(f: &Fixture, run_id: &str) -> Value {
    let pdf = f
        .core
        .call(
            "reader.load",
            json!({"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}),
        )
        .unwrap();
    json!({"workspaceId":crate::workspace_id(&f.core.root),"runId":run_id,"paperId":f.paper["id"],"attachmentKey":"ATTACHA1",
        "sourceSha256":pdf["sha256"],"sourceSnapshot":pdf["sourceSnapshot"],"page":2,"pageCount":3,
        "pageBox":[0,0,200,200],"pdfRect":[10,20,50,50],"rotation":0,"renderScale":1.0,
        "pngBase64":STANDARD.encode(image_bytes(40,30,ImageFormat::Png)),"confirmed":true,
        "caption":"Figure 999. User supplied text","usageNote":"Synthetic crop verification"})
}

fn copy_directory(source: &Path, target: &Path) {
    managed_files::reject_reparse(source).unwrap();
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        managed_files::reject_reparse(&entry.path()).unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_directory(&entry.path(), &target.join(entry.file_name()));
        } else {
            assert!(!target.join(entry.file_name()).exists());
            fs::copy(entry.path(), target.join(entry.file_name())).unwrap();
        }
    }
}

fn restore_target(root: &Path, workspace_id: &str) -> Core {
    let paths = crate::CorePaths::defaults(root);
    fs::write(root.join(".research-workbench.json"),json!({"schemaVersion":1,"id":workspace_id,"name":"Independent restoration copy","paths":paths}).to_string()).unwrap();
    Core::open(root).unwrap()
}

fn ordinary_rows(db: &Connection) -> BTreeMap<String, Vec<String>> {
    let names=db.prepare("SELECT name FROM pragma_table_list WHERE schema='main' AND type IN ('table','virtual') AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap()
        .query_map([],|row|row.get::<_,String>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    names
        .into_iter()
        .map(|name| {
            let mut query = db
                .prepare(&format!("SELECT * FROM \"{}\"", name.replace('"', "\"\"")))
                .unwrap();
            let columns = query
                .column_names()
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>();
            let mut rows = query
                .query_map([], |row| {
                    Ok(columns
                        .iter()
                        .enumerate()
                        .filter(|(_, column)| {
                            name != "note_projections" || column.as_str() != "updated_at"
                        })
                        .map(|(index, column)| {
                            (
                                column.clone(),
                                format!("{:?}", row.get::<_, SqlValue>(index).unwrap()),
                            )
                        })
                        .collect::<BTreeMap<_, _>>())
                })
                .unwrap()
                .map(|row| serde_json::to_string(&row.unwrap()).unwrap())
                .collect::<Vec<_>>();
            rows.sort();
            (name, rows)
        })
        .collect()
}

fn inventory(root: &Path) -> BTreeMap<String, Option<String>> {
    fn visit(root: &Path, path: &Path, items: &mut BTreeMap<String, Option<String>>) {
        managed_files::reject_reparse(path).unwrap();
        let key = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if path.is_dir() {
            items.insert(key, None);
            for entry in fs::read_dir(path).unwrap() {
                visit(root, &entry.unwrap().path(), items);
            }
        } else {
            items.insert(key, Some(hash(&fs::read(path).unwrap())));
        }
    }
    let mut items = BTreeMap::new();
    visit(root, root, &mut items);
    items
}

#[test]
#[ignore = "requires an accepted production C freeze through RWB_C5_FREEZE_DIR"]
fn actual_c5_freeze_retains_every_row_and_historical_tree_after_assets_and_restore() {
    let freeze = PathBuf::from(
        std::env::var("RWB_C5_FREEZE_DIR")
            .expect("RWB_C5_FREEZE_DIR must name an accepted C freeze"),
    );
    let report: Value =
        serde_json::from_slice(&fs::read(freeze.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(report["status"], "passed");
    assert_eq!(report["sourceSchema"], 5);
    let original_inventory = inventory(&freeze);
    let source = freeze.join("source-backup");
    let old = Connection::open_with_flags(
        source.join("workbench.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        old.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        5
    );
    let fixture = Connection::open_in_memory().unwrap();
    fixture
        .execute_batch(include_str!(
            "../tests/fixtures/agent-data-schema-0.1.5-stage-c.sql"
        ))
        .unwrap();
    let object_shapes = |db: &Connection| {
        db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name").unwrap()
        .query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,Option<String>>(3)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap()
    };
    assert_eq!(object_shapes(&old), object_shapes(&fixture));
    let before = ordinary_rows(&old);
    let trees = crate::retained_managed_trees(&old).unwrap();
    assert!(!trees.is_empty());
    assert!(trees.iter().any(|tree| tree.domain == "skills"));
    assert!(trees.iter().any(|tree| tree.domain == "projects"));
    assert!(before["skill_versions"].len() > 1);
    assert!(before["project_knowledge_versions"].len() > 1);
    let temp = tempfile::tempdir().unwrap();
    fs::copy(
        source.join("workbench.sqlite"),
        temp.path().join("workbench.sqlite"),
    )
    .unwrap();
    copy_directory(&source.join("managed"), &temp.path().join("vault"));
    copy_directory(&source.join("notes"), &temp.path().join("vault/notes"));
    let expected_managed = inventory(&source.join("managed"));
    let core = Core::open(temp.path()).unwrap();
    let mut after = ordinary_rows(&core.db.lock().unwrap());
    after.retain(|table, _| before.contains_key(table));
    assert_eq!(after, before);
    for tree in &trees {
        managed_files::verify_tree(
            &core.paths.vault_dir.join(&tree.relative_root),
            &tree.manifest,
        )
        .unwrap();
    }
    seed_run(&core, "run-actual-c5", json!([]), json!([]));
    let bytes = image_bytes(9, 11, ImageFormat::Png);
    let asset = saved_asset(&core, "run-actual-c5", &bytes);
    let mut after = ordinary_rows(&core.db.lock().unwrap());
    after.retain(|table, _| before.contains_key(table));
    assert_eq!(after, before);
    let backup = core.call("backup", json!({})).unwrap();
    let backup_path = PathBuf::from(text(&backup, "path"));
    for tree in &trees {
        managed_files::verify_tree(
            &backup_path.join("managed").join(&tree.relative_root),
            &tree.manifest,
        )
        .unwrap();
    }
    let destination = tempfile::tempdir().unwrap();
    let restored = restore_target(destination.path(), &crate::workspace_id(&core.root));
    let target_backup = restored.paths.backups_dir.join("source-backup");
    copy_directory(&backup_path, &target_backup);
    restored
        .call(
            "backup.restore",
            json!({"path":target_backup,"confirmed":true}),
        )
        .unwrap();
    let mut after = ordinary_rows(&restored.db.lock().unwrap());
    after.retain(|table, _| before.contains_key(table));
    assert_eq!(after, before);
    for tree in &trees {
        managed_files::verify_tree(
            &restored.paths.vault_dir.join(&tree.relative_root),
            &tree.manifest,
        )
        .unwrap();
    }
    assert_eq!(
        read_asset(&restored, "run-actual-c5", &asset).unwrap()["sha256"],
        hash(&bytes)
    );
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let mut after = ordinary_rows(&reopened.db.lock().unwrap());
    after.retain(|table, _| before.contains_key(table));
    assert_eq!(after, before);
    assert_eq!(
        read_asset(&reopened, "run-actual-c5", &asset).unwrap()["sha256"],
        hash(&bytes)
    );
    assert_eq!(inventory(&source.join("managed")), expected_managed);
    assert_eq!(inventory(&freeze), original_inventory);
}

#[test]
fn png_and_jpeg_require_full_decode_with_actual_dimensions() {
    for (format, mime) in [
        (ImageFormat::Png, "image/png"),
        (ImageFormat::Jpeg, "image/jpeg"),
    ] {
        let bytes = image_bytes(13, 17, format);
        let info = decode_image(&bytes).unwrap();
        assert_eq!(
            info,
            ImageInfo {
                mime,
                width: 13,
                height: 17
            }
        );
        let broken = &bytes[..bytes.len() / 2];
        assert!(decode_image(broken).is_err());
    }
    assert!(decode_image(b"not an image").is_err());
    assert!(decode_image(&[]).is_err());
    assert!(decode_image(b"GIF89a\x01\x00\x01\x00").is_err());
}

#[test]
fn image_limits_reject_large_dimensions_and_pixel_product() {
    assert!(pixel_limits(0, 10).is_err());
    assert!(pixel_limits(10, 0).is_err());
    assert!(pixel_limits(u64::from(MAX_DIMENSION) + 1, 1).is_err());
    assert!(pixel_limits(8000, 8000).is_err());
    assert!(pixel_limits(u64::MAX, u64::MAX).is_err());
    assert!(pixel_limits(4000, 8000).is_ok());
    assert!(decode_image(&vec![0; MAX_IMAGE_BYTES as usize + 1]).is_err());
}

#[test]
fn actual_block_ordinal_and_caption_preserve_duplicate_parser_labels() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("one.png"),
        image_bytes(3, 4, ImageFormat::Png),
    )
    .unwrap();
    let loaded = synthetic_loaded(
        temp.path(),
        json!([
            {"type":"text","text":"Methods","text_level":2},
            {"type":"image","parserLabel":"figure-1","image_caption":["Fig. 10. Caption"],"img_path":"one.png","page_idx":6},
            {"type":"image","parserLabel":"figure-1","image_caption":["model response without a publication number"],"img_path":"one.png","page_idx":6},
            {"type":"table","parserLabel":"table-1","table_caption":["Table 4. Caption"],"img_path":"one.png","page_idx":0}
        ]),
    );
    let rows = sources_for_loaded(&loaded, "Synthetic paper").unwrap();
    assert_eq!(rows.len(), 3);
    assert_ne!(rows[0].candidate["id"], rows[1].candidate["id"]);
    assert_eq!(rows[0].candidate["sourceOrdinal"], 1);
    assert_eq!(rows[0].candidate["figureNumber"], "Figure 10");
    assert!(rows[1].candidate["figureNumber"].is_null());
    assert_eq!(rows[2].candidate["figureNumber"], "Table 4");
    assert_eq!(rows[2].candidate["kind"], "table");
    assert_eq!(rows[0].candidate["parserPage"], 7);
    assert!(rows[0].candidate["page"].is_null());
    assert_eq!(rows[0].candidate["pageVerification"], "unverified");
    assert_eq!(rows[0].candidate["sectionIds"], json!(["methods"]));
    assert_eq!(rows[0].candidate["sourceSha256"], hash(b"synthetic-pdf"));
    assert!(rows[0].candidate["assetRef"].is_null());
}

#[test]
fn absent_corrupt_and_escaping_images_remain_metadata_only() {
    let temp = tempfile::tempdir().unwrap();
    let corrupt = b"damaged original image";
    fs::write(temp.path().join("broken.png"), corrupt).unwrap();
    let paths = [
        "broken.png",
        "missing.png",
        "../outside.png",
        "/absolute.png",
        "images\\unsafe.png",
        "https://example.invalid/image.png",
        "",
    ];
    let blocks = json!(paths
        .iter()
        .map(|path| json!({"type":"image","img_path":path,"image_caption":"Fig. 1. Caption"}))
        .collect::<Vec<_>>());
    let loaded = synthetic_loaded(temp.path(), blocks);
    let rows = sources_for_loaded(&loaded, "Synthetic").unwrap();
    assert_eq!(rows.len(), paths.len());
    for row in &rows {
        assert_eq!(row.candidate["availability"], "metadata-only");
        assert!(!text(&row.candidate, "unavailableReason").is_empty());
        assert!(row.candidate["assetRef"].is_null());
    }
    assert_eq!(rows[0].candidate["imageSha256"], hash(corrupt));
    assert!(rows[1].candidate["imageSha256"].is_null());
    let mut unverified = loaded;
    unverified.resolution["contentVerification"] = json!("unverified");
    let row = &sources_for_loaded(&unverified, "Synthetic").unwrap()[0].candidate;
    assert!(row["sourceSha256"].is_null());
    assert_eq!(row["sourceVerification"], "unverified");
}

#[cfg(windows)]
#[test]
fn mineru_image_inside_junction_is_not_read() {
    let temp = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    fs::write(
        external.path().join("image.png"),
        image_bytes(2, 2, ImageFormat::Png),
    )
    .unwrap();
    let link = temp.path().join("images");
    let quoted = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "''"));
    let command = format!(
        "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path {} -Target {} | Out-Null",
        quoted(&link),
        quoted(external.path())
    );
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &command])
        .status()
        .unwrap();
    assert!(status.success());
    let loaded = synthetic_loaded(
        temp.path(),
        json!([{"type":"image","img_path":"images/image.png","image_caption":"Fig. 1."}]),
    );
    let rows = sources_for_loaded(&loaded, "Synthetic").unwrap();
    assert_eq!(rows[0].candidate["availability"], "metadata-only");
    assert!(text(&rows[0].candidate, "unavailableReason").contains("重解析点"));
    fs::remove_dir(link).unwrap();
}

#[test]
fn asset_capture_is_idempotent_and_never_writes_mineru_source() {
    let (f, figures) = figure_fixture();
    let source_png = fs::read(f.caches.join("101/images/original.png")).unwrap();
    seed_run(
        &f.core,
        "run-capture",
        json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]),
        figures.clone(),
    );
    let first = f
        .core
        .journal_club_capture_figures("run-capture", &figures)
        .unwrap();
    let second = f
        .core
        .journal_club_capture_figures("run-capture", &first["candidates"])
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first["candidates"].as_array().unwrap().len(), 3);
    assert!(first["candidates"][2]["assetRef"].is_null());
    assert_eq!(
        f.core
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM journal_club_assets", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        STANDARD
            .decode(text(
                &read_asset(&f.core, "run-capture", &first["candidates"][0]["assetRef"]).unwrap(),
                "base64"
            ))
            .unwrap(),
        source_png
    );
    assert_eq!(
        fs::read(f.caches.join("101/images/original.png")).unwrap(),
        source_png
    );
}

#[test]
fn preview_and_capture_reject_changed_image_and_changed_parser() {
    let (f, figures) = figure_fixture();
    seed_run(
        &f.core,
        "run-drift",
        json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]),
        figures.clone(),
    );
    let candidate = &figures[0];
    let request = json!({"workspaceId":crate::workspace_id(&f.core.root),"paperId":f.paper["id"],"attachmentKey":"ATTACHA1","candidateId":candidate["id"],"sourceFingerprint":candidate["sourceFingerprint"]});
    let preview = f
        .core
        .call("journal-club.figures.preview", request.clone())
        .unwrap();
    assert_eq!(preview["mime"], "image/png");
    fs::write(
        f.caches.join("101/images/original.png"),
        image_bytes(41, 30, ImageFormat::Png),
    )
    .unwrap();
    assert!(f
        .core
        .call("journal-club.figures.preview", request.clone())
        .is_err());
    assert!(f
        .core
        .journal_club_capture_figures("run-drift", &figures)
        .is_err());
    fs::write(
        f.caches.join("101/images/original.png"),
        image_bytes(40, 30, ImageFormat::Png),
    )
    .unwrap();
    fs::write(f.caches.join("101/full.md"), "Changed parser source.").unwrap();
    f.core.mineru_invalidate();
    assert!(f
        .core
        .call("journal-club.figures.preview", request)
        .is_err());
    assert!(f
        .core
        .journal_club_capture_figures("run-drift", &figures)
        .is_err());
    assert_eq!(
        f.core
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM journal_club_assets", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn metadata_only_and_missing_attachment_never_load_a_default_pdf_figure() {
    let (f, figures) = figure_fixture();
    assert_eq!(figures.as_array().unwrap().len(), 3);
    let requests = f.zotero.requests.lock().unwrap().clone();
    for key in [Value::Null, json!(""), json!("../invalid"), json!(true)] {
        let result = f
            .core
            .journal_club_figure_candidates(&json!([{"paperId":f.paper["id"],"attachmentKey":key}]))
            .unwrap();
        assert_eq!(result["candidates"], json!([]));
        assert_eq!(result["issues"].as_array().unwrap().len(), 1);
    }
    let result = f
        .core
        .journal_club_figure_candidates(
            &json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1","metadataOnly":true}]),
        )
        .unwrap();
    assert_eq!(result["candidates"], json!([]));
    assert_eq!(*f.zotero.requests.lock().unwrap(), requests);
}

#[test]
fn saved_assets_are_scoped_by_run_and_require_workspace_identity() {
    let (_temp, core) = crate::test_support::core();
    seed_run(&core, "run-one", json!([]), json!([]));
    seed_run(&core, "run-two", json!([]), json!([]));
    let asset = saved_asset(&core, "run-one", &image_bytes(4, 5, ImageFormat::Png));
    assert!(read_asset(&core, "run-one", &asset).is_ok());
    assert!(read_asset(&core, "run-two", &asset).is_err());
    for workspace in [Value::Null, json!("workspace-other")] {
        assert!(core
            .call(
                "journal-club.asset.read",
                json!({"workspaceId":workspace,"runId":"run-one","assetId":asset["id"]})
            )
            .is_err());
    }
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE journal_club_runs SET workspace_id='workspace-other' WHERE id='run-one'",
            [],
        )
        .unwrap();
    assert!(read_asset(&core, "run-one", &asset).is_err());
}

#[test]
fn saved_image_tampering_blocks_read_backup_and_existing_asset_reuse() {
    let (_temp, core) = crate::test_support::core();
    seed_run(&core, "run-tamper", json!([]), json!([]));
    let original = image_bytes(5, 5, ImageFormat::Png);
    let asset = saved_asset(&core, "run-tamper", &original);
    let tree = asset_record(&core.db.lock().unwrap(), text(&asset, "id"))
        .unwrap()
        .unwrap()
        .1;
    let path = core
        .paths
        .vault_dir
        .join(tree.relative_root)
        .join("image.png");
    fs::write(&path, b"changed stored bytes").unwrap();
    assert!(read_asset(&core, "run-tamper", &asset).is_err());
    assert!(core.call("backup", json!({})).is_err());
    assert!(core
        .prepare_image("run-tamper", &original, &decode_image(&original).unwrap())
        .is_err());
    assert_eq!(fs::read(path).unwrap(), b"changed stored bytes");
}

#[test]
fn altered_asset_identity_root_and_manifest_are_rejected() {
    for alteration in ["data", "relative_root", "tree_hash", "manifest"] {
        let (_temp, core) = crate::test_support::core();
        seed_run(&core, "run-record", json!([]), json!([]));
        let asset = saved_asset(&core, "run-record", &image_bytes(4, 4, ImageFormat::Png));
        let replacement = match alteration {
            "data" => {
                let mut data = asset.clone();
                data["runId"] = json!("run-else");
                data.to_string()
            }
            "relative_root" => "journal-club/run-record/assets/wrong/content".into(),
            "tree_hash" => hash(b"wrong"),
            _ => "{}".into(),
        };
        core.db
            .lock()
            .unwrap()
            .execute(
                &format!("UPDATE journal_club_assets SET {alteration}=?1 WHERE id=?2"),
                params![replacement, text(&asset, "id")],
            )
            .unwrap();
        assert!(read_asset(&core, "run-record", &asset).is_err());
        assert!(validate_records(&core.db.lock().unwrap()).is_err());
        assert!(core.call("backup", json!({})).is_err());
    }
}

#[test]
fn confirmed_crop_saves_physical_page_and_source_without_invented_figure_number() {
    let f = fixture();
    let run = seed_run(
        &f.core,
        "run-crop",
        json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]),
        json!([]),
    );
    let request = crop_request(&f, "run-crop");
    let saved = f
        .core
        .call("journal-club.crop.save", request.clone())
        .unwrap();
    let candidate = &saved["candidate"];
    assert_eq!(candidate["page"], 2);
    assert_eq!(
        candidate["pageVerification"],
        "user-confirmed-physical-page"
    );
    assert_eq!(
        candidate["pageCountVerification"],
        "pdf-structure-and-pdfjs"
    );
    assert!(candidate["figureNumber"].is_null());
    assert_eq!(candidate["sourceSha256"], request["sourceSha256"]);
    assert_eq!(candidate["originKind"], "user-pdf-crop");
    assert_eq!(saved["run"]["report"], run["report"]);
    assert_eq!(saved["run"]["figures"].as_array().unwrap().len(), 1);
    let second = f.core.call("journal-club.crop.save", request).unwrap();
    assert_eq!(saved, second);
    assert_eq!(
        f.core
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM journal_club_assets", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        read_asset(&f.core, "run-crop", &candidate["assetRef"]).unwrap()["width"],
        40
    );
}

#[test]
fn crop_rejects_unconfirmed_identity_page_rectangle_rotation_scale_and_dimensions() {
    let f = fixture();
    seed_run(
        &f.core,
        "run-crop-invalid",
        json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]),
        json!([]),
    );
    let original = crop_request(&f, "run-crop-invalid");
    for (key, value) in [
        ("confirmed", json!(false)),
        ("sourceSha256", json!(hash(b"wrong"))),
        ("paperId", json!("other-paper")),
        ("attachmentKey", json!("OTHER123")),
        ("page", json!(0)),
        ("page", json!(4)),
        ("pageCount", json!(4)),
        ("pdfRect", json!([0, 0, 201, 50])),
        ("pdfRect", json!([50, 20, 10, 50])),
        ("pageBox", json!([0, 0, 0, 0])),
        ("rotation", json!(45)),
        ("renderScale", json!(0)),
        ("pngBase64", json!("not-base64")),
        (
            "pngBase64",
            json!(STANDARD.encode(image_bytes(41, 33, ImageFormat::Png))),
        ),
        (
            "pngBase64",
            json!(STANDARD.encode(image_bytes(40, 30, ImageFormat::Jpeg))),
        ),
        ("linkedCandidateId", json!("other-candidate")),
    ] {
        let mut request = original.clone();
        request[key] = value;
        assert!(
            f.core.call("journal-club.crop.save", request).is_err(),
            "accepted invalid {key}"
        );
    }
    assert_eq!(
        f.core
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM journal_club_assets", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        run_record(&f.core, &f.core.db.lock().unwrap(), "run-crop-invalid").unwrap()["revision"],
        1
    );
}

#[test]
fn rotated_crop_uses_pdf_points_and_keeps_linked_publication_number() {
    let f = fixture();
    let original = json!({"id":"figure-linked","paperId":f.paper["id"],"attachmentKey":"ATTACHA1","kind":"table","figureNumber":"Table 6","caption":"Table 6. Original caption","parserPage":1});
    seed_run(
        &f.core,
        "run-rotated",
        json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]),
        json!([original]),
    );
    let mut request = crop_request(&f, "run-rotated");
    request["rotation"] = json!(90);
    request["pngBase64"] = json!(STANDARD.encode(image_bytes(30, 40, ImageFormat::Png)));
    request["caption"] = json!("");
    request["linkedCandidateId"] = json!("figure-linked");
    let candidate = f.core.call("journal-club.crop.save", request).unwrap()["candidate"].clone();
    assert_eq!(candidate["figureNumber"], "Table 6");
    assert_eq!(candidate["kind"], "table");
    assert_eq!(candidate["caption"], "Table 6. Original caption");
    assert_eq!(candidate["crop"]["rotation"], 90);
    assert_eq!(candidate["page"], 2);
    assert_eq!(candidate["parserPage"], 1);
}

#[test]
fn crop_asset_registration_and_candidate_append_rollback_together() {
    let f = fixture();
    seed_run(
        &f.core,
        "run-crop-transaction",
        json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]),
        json!([]),
    );
    let request = crop_request(&f, "run-crop-transaction");
    f.core.db.lock().unwrap().execute_batch("CREATE TRIGGER deny_crop_update BEFORE UPDATE ON journal_club_runs BEGIN SELECT RAISE(ABORT,'synthetic write failure'); END;").unwrap();
    assert!(f
        .core
        .call("journal-club.crop.save", request.clone())
        .is_err());
    assert_eq!(
        f.core
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM journal_club_assets", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        run_record(&f.core, &f.core.db.lock().unwrap(), "run-crop-transaction").unwrap()["figures"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    f.core
        .db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER deny_crop_update;")
        .unwrap();
    assert!(f.core.call("journal-club.crop.save", request).is_ok());
}

#[test]
fn crop_rejects_altered_source_identity_and_replaced_pdf_bytes() {
    let f = fixture();
    seed_run(
        &f.core,
        "run-pdf-drift",
        json!([{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]),
        json!([]),
    );
    let request = crop_request(&f, "run-pdf-drift");
    let mut altered_identity = request.clone();
    altered_identity["sourceSnapshot"]["libraryIdentity"] = json!("unrelated-library");
    assert!(f
        .core
        .call("journal-club.crop.save", altered_identity)
        .unwrap_err()
        .contains("来源身份"));
    let path = f
        .temp
        .path()
        .join("zotero-data/storage/ATTACHA1/original.pdf");
    fs::write(
        path,
        crate::attachment_tests::pdf("Synthetic changed PDF contents", 3),
    )
    .unwrap();
    assert!(f.core.call("journal-club.crop.save", request).is_err());
    assert_eq!(
        f.core
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM journal_club_assets", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        run_record(&f.core, &f.core.db.lock().unwrap(), "run-pdf-drift").unwrap()["figures"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn selection_replace_and_clear_preserve_report_and_reject_unknown_fields() {
    let (_temp, core) = crate::test_support::core();
    let run = seed_run(
        &core,
        "run-selection",
        json!([]),
        json!([{"id":"figure-one"},{"id":"figure-two"}]),
    );
    let workspace = crate::workspace_id(&core.root);
    let first = json!([{"candidateId":"figure-one","selected":true,"reportSectionIds":["methods"],"usageNote":"Method evidence"}]);
    let saved = core
        .call(
            "journal-club.selection.save",
            json!({"workspaceId":workspace,"runId":"run-selection","items":first}),
        )
        .unwrap();
    assert_eq!(saved["run"]["report"], run["report"]);
    let second =
        json!([{"candidateId":"figure-two","selected":true,"reportSectionIds":["results"]}]);
    let saved = core
        .call(
            "journal-club.selection.save",
            json!({"workspaceId":workspace,"runId":"run-selection","items":second}),
        )
        .unwrap();
    assert_eq!(saved["run"]["selections"], second);
    for invalid in [
        json!([{"candidateId":"missing","selected":true,"reportSectionIds":[]}]),
        json!([{"candidateId":"figure-one","selected":true,"reportSectionIds":["unknown"]}]),
        json!([{"candidateId":"figure-one","selected":true,"reportSectionIds":[],"report":"unauthorized"}]),
        json!([{"candidateId":"figure-one","selected":true,"reportSectionIds":[],"usageNote":1}]),
        json!([{"candidateId":"figure-one","selected":true,"reportSectionIds":[]},{"candidateId":"figure-one","selected":true,"reportSectionIds":[]}]),
    ] {
        assert!(core
            .call(
                "journal-club.selection.save",
                json!({"workspaceId":workspace,"runId":"run-selection","items":invalid})
            )
            .is_err());
        assert_eq!(
            run_record(&core, &core.db.lock().unwrap(), "run-selection").unwrap()["selections"],
            second
        );
    }
    let cleared = core
        .call(
            "journal-club.selection.save",
            json!({"workspaceId":workspace,"runId":"run-selection","items":[]}),
        )
        .unwrap();
    assert_eq!(cleared["run"]["selections"], json!([]));
    assert_eq!(cleared["run"]["report"], run["report"]);
}

#[test]
fn image_assets_reopen_and_restore_in_an_independent_directory() {
    let (temp, core) = crate::test_support::core();
    seed_run(&core, "run-restore", json!([]), json!([]));
    let bytes = image_bytes(7, 9, ImageFormat::Png);
    let asset = saved_asset(&core, "run-restore", &bytes);
    let backup = core.call("backup", json!({})).unwrap();
    let backup_path = PathBuf::from(text(&backup, "path"));
    let backup_db = fs::read(backup_path.join("workbench.sqlite")).unwrap();
    assert_eq!(backup["managedFiles"]["verified"], true);
    assert_eq!(backup["managedFiles"]["trees"][0]["domain"], "journal-club");
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(
        STANDARD
            .decode(text(
                &read_asset(&reopened, "run-restore", &asset).unwrap(),
                "base64"
            ))
            .unwrap(),
        bytes
    );
    let destination = tempfile::tempdir().unwrap();
    let target = restore_target(destination.path(), &crate::workspace_id(&reopened.root));
    let target_backup = target.paths.backups_dir.join("source-backup");
    copy_directory(&backup_path, &target_backup);
    let restored = target
        .call(
            "backup.restore",
            json!({"path":target_backup,"confirmed":true}),
        )
        .unwrap();
    assert_eq!(restored["managedFiles"]["verified"], true);
    assert_eq!(
        STANDARD
            .decode(text(
                &read_asset(&target, "run-restore", &asset).unwrap(),
                "base64"
            ))
            .unwrap(),
        bytes
    );
    assert_eq!(
        fs::read(backup_path.join("workbench.sqlite")).unwrap(),
        backup_db
    );
    drop(target);
    let target = Core::open(destination.path()).unwrap();
    assert_eq!(
        read_asset(&target, "run-restore", &asset).unwrap()["sha256"],
        hash(&bytes)
    );
}

#[test]
fn every_asset_write_keeps_frozen_schema_two_three_and_actual_four_rows() {
    for schema in [2, 3, 4] {
        let temp = tempfile::tempdir().unwrap();
        let old =
            crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(), schema);
        let before = crate::agent_data_compatibility_tests::legacy_rows(&old);
        drop(old);
        let core = Core::open(temp.path()).unwrap();
        assert_eq!(
            crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),
            before
        );
        seed_run(&core, "run-legacy", json!([]), json!([]));
        saved_asset(&core, "run-legacy", &image_bytes(2, 3, ImageFormat::Png));
        assert_eq!(
            crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),
            before
        );
        let backup = core.call("backup", json!({})).unwrap();
        let destination = tempfile::tempdir().unwrap();
        let restored = restore_target(destination.path(), &crate::workspace_id(&core.root));
        let target_backup = restored.paths.backups_dir.join("source-backup");
        copy_directory(Path::new(text(&backup, "path")), &target_backup);
        restored
            .call(
                "backup.restore",
                json!({"path":target_backup,"confirmed":true}),
            )
            .unwrap();
        assert_eq!(
            crate::agent_data_compatibility_tests::legacy_rows(&restored.db.lock().unwrap()),
            before
        );
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(
            crate::agent_data_compatibility_tests::legacy_rows(&reopened.db.lock().unwrap()),
            before
        );
        assert_eq!(
            retained_trees(&reopened.db.lock().unwrap()).unwrap().len(),
            1
        );
    }
}

#[test]
#[ignore = "requires read-only source paths through RWB_REAL_MINERU_DIR and RWB_REAL_PDF"]
fn real_mineru_bytes_in_isolated_copy_match_candidates_previews_and_retained_assets() {
    let source = PathBuf::from(
        std::env::var("RWB_REAL_MINERU_DIR").expect("read-only MinerU source directory required"),
    );
    let pdf_path =
        PathBuf::from(std::env::var("RWB_REAL_PDF").expect("read-only PDF source required"));
    let original_inventory = inventory(&source);
    let pdf_bytes = fs::read(&pdf_path).unwrap();
    let pdf_sha = hash(&pdf_bytes);
    let mapping: Value =
        serde_json::from_slice(&fs::read(source.join("_llm_source.json")).unwrap()).unwrap();
    let parent = text(&mapping, "parentItemKey");
    let attachment = text(&mapping, "attachmentKey");
    assert!(crate::reading::valid_id(parent));
    assert!(crate::reading::valid_id(attachment));
    let filename = text(&mapping, "sourceFilename");
    assert_eq!(Path::new(filename).components().count(), 1);
    let temp = tempfile::tempdir().unwrap();
    let cache_root = temp.path().join("mineru");
    let cache = cache_root.join(mapping["attachmentId"].as_u64().unwrap().to_string());
    copy_directory(&source, &cache);
    let data = temp.path().join("zotero-data");
    let storage = data.join("storage").join(attachment);
    fs::create_dir_all(&storage).unwrap();
    fs::write(storage.join(filename), &pdf_bytes).unwrap();
    // The real source mapping has no source content hash. Add the measured input
    // hash only to this isolated copy; the source cache remains unchanged.
    let mut verified_mapping = mapping.clone();
    verified_mapping["contentSha256"] = json!(pdf_sha);
    fs::write(cache.join("_llm_source.json"), verified_mapping.to_string()).unwrap();
    let zotero = crate::attachment_tests::FakeZotero::start(vec![
        json!({"key":parent,"version":1,"data":{"itemType":"journalArticle","title":"Real source bytes through a simulated local API","abstractNote":"","creators":[],"tags":[],"collections":[]}}),
        json!({"key":attachment,"version":1,"data":{"itemType":"attachment","parentItem":parent,"filename":filename,"title":filename,"contentType":"application/pdf","linkMode":"imported_file"}}),
    ]);
    let core = Core::open(temp.path().join("workspace")).unwrap();
    core.put_setting("zoteroUrl", &json!(zotero.url)).unwrap();
    core.put_setting("zoteroProfileDiscovery", &json!(false))
        .unwrap();
    core.put_setting("zoteroDataDir", &json!(data)).unwrap();
    core.put_setting("mineruRoot", &json!(cache_root)).unwrap();
    let paper = core.save_paper(json!({"key":parent,"title":"Real source bytes through a simulated local API","source":"zotero-local-api"})).unwrap();
    let loaded_pdf = core
        .call(
            "reader.load",
            json!({"paperId":paper["id"],"attachmentKey":attachment}),
        )
        .unwrap();
    assert_eq!(loaded_pdf["sha256"], pdf_sha);
    let expected: Value =
        serde_json::from_slice(&fs::read(source.join("content_list.json")).unwrap()).unwrap();
    let expected_count = expected
        .as_array()
        .unwrap()
        .iter()
        .filter(|block| matches!(text(block, "type"), "image" | "chart" | "table"))
        .count();
    let prepared = core
        .journal_club_figure_candidates(
            &json!([{"paperId":paper["id"],"attachmentKey":attachment}]),
        )
        .unwrap();
    let figures = prepared["candidates"].as_array().unwrap();
    assert_eq!(figures.len(), expected_count);
    assert!(figures.len() > 1);
    let mut ids = std::collections::BTreeSet::new();
    let mut available = 0;
    for candidate in figures {
        assert!(ids.insert(text(candidate, "id")));
        assert!(candidate["page"].is_null());
        assert_eq!(candidate["pageVerification"], "unverified");
        assert_eq!(candidate["sourceVerification"], "sha256-verified");
        assert_eq!(candidate["sourceSha256"], pdf_sha);
        assert_eq!(candidate["recommendationBasis"], "caption-and-text");
        if candidate["availability"] == "available" {
            available += 1;
            assert!(candidate["imageSha256"].is_string());
        } else {
            assert_eq!(candidate["availability"], "metadata-only");
            assert!(!text(candidate, "unavailableReason").is_empty());
        }
    }
    assert!(available > 0);
    for candidate in figures
        .iter()
        .filter(|candidate| candidate["availability"] == "available")
        .take(3)
    {
        let preview=core.call("journal-club.figures.preview",json!({"workspaceId":crate::workspace_id(&core.root),"paperId":paper["id"],"attachmentKey":attachment,"candidateId":candidate["id"],"sourceFingerprint":candidate["sourceFingerprint"]})).unwrap();
        assert_eq!(preview["sha256"], candidate["imageSha256"]);
        decode_image(&STANDARD.decode(text(&preview, "base64")).unwrap()).unwrap();
    }
    seed_run(
        &core,
        "run-real-source",
        json!([{"paperId":paper["id"],"attachmentKey":attachment}]),
        json!(figures),
    );
    let captured = core
        .journal_club_capture_figures("run-real-source", &json!(figures))
        .unwrap();
    let mut hashes = std::collections::BTreeSet::new();
    for candidate in captured["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|candidate| candidate["availability"] == "available")
    {
        let saved = read_asset(&core, "run-real-source", &candidate["assetRef"]).unwrap();
        assert_eq!(saved["sha256"], candidate["imageSha256"]);
        hashes.insert(text(candidate, "imageSha256").to_string());
    }
    assert_eq!(
        retained_trees(&core.db.lock().unwrap()).unwrap().len(),
        hashes.len()
    );
    let backup = core.call("backup", json!({})).unwrap();
    assert_eq!(backup["managedFiles"]["uniqueTreeCount"], hashes.len());
    println!("Real bytes with simulated local API: {expected_count} candidates, {available} decoded, {} unique retained assets; physical parser pages remain unverified.",hashes.len());
    assert_eq!(inventory(&source), original_inventory);
    assert_eq!(hash(&fs::read(pdf_path).unwrap()), pdf_sha);
}
