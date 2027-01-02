//! Stacked sources: packs over a base game (#264).
use quasar_assets::{
    Asset, AssetError, AssetErrorKind, AssetLoader, AssetPath, AssetServer, AssetSource,
    BytesLoader, FileSource, Layer, LayeredSource, LoadContext, MemorySource,
};
use std::sync::Arc;

fn p(path: &str) -> AssetPath {
    AssetPath::parse(path).unwrap()
}

/// A source whose files hold its own name.
fn source(name: &str, paths: &[&str]) -> Arc<dyn AssetSource> {
    let mut source = MemorySource::new(name);
    for path in paths {
        source.insert(path, name).unwrap();
    }
    Arc::new(source)
}

fn names(paths: &[AssetPath]) -> Vec<&str> {
    paths.iter().map(AssetPath::as_str).collect()
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

/// [player pack B, player pack A, base game], highest first.
fn packs() -> LayeredSource {
    let base = source(
        "base",
        &[
            "lang/en.json",
            "textures/block/dirt.png",
            "textures/block/old_brick.png",
            "textures/block/old_tile.png",
            "textures/block/stone.png",
            "textures/item/apple.png",
        ],
    );
    let a = source(
        "a",
        &[
            "lang/en.json",
            "textures/block/old_brick.png",
            "textures/block/stone.png",
        ],
    );
    let b = source(
        "b",
        &[
            "lang/en.json",
            "textures/block/old_new.png",
            "textures/block/marble.png",
        ],
    );
    LayeredSource::from_layers(
        "game",
        [
            Layer::new("base", base),
            Layer::new("a", a),
            Layer::new("b", b).hide("textures/block/old_*").unwrap(),
        ],
    )
}

#[test]
fn a_pack_hides_files_below_it_but_not_its_own() {
    let stack = packs();
    assert_eq!(stack.provider(&p("textures/block/stone.png")), Some("a"));
    assert_eq!(stack.provider(&p("textures/block/dirt.png")), Some("base"));
    assert_eq!(stack.provider(&p("textures/block/old_new.png")), Some("b"));
    for hidden in ["old_brick.png", "old_tile.png"] {
        let path = p("textures/block").join(hidden).unwrap();
        assert!(!stack.exists(&path));
        assert_eq!(stack.provider(&path), None);
        for result in [stack.read(&path), stack.read_limited(&path, 100)] {
            assert_eq!(result.unwrap_err().kind(), AssetErrorKind::NotFound);
        }
    }
    let mut server = AssetServer::new();
    server.mount("", Arc::new(stack)).unwrap();
    assert!(!server.exists("textures/block/old_brick.png"));
    let blocks = server.list("textures/block", false).unwrap();
    assert_eq!(
        names(&blocks),
        [
            "textures/block/dirt.png",
            "textures/block/marble.png",
            "textures/block/old_new.png",
            "textures/block/stone.png"
        ]
    );
    // What is listed is exactly what can be read.
    let all = server.list("", true).unwrap();
    assert_eq!(all.len(), 6);
    assert!(all.iter().all(|path| server.read(path).is_ok()));

    // Rules can be code, and a pattern must be able to match a path.
    let quiet =
        Layer::new("quiet", source("quiet", &[])).hide_if(|path| path.extension() == Some("ogg"));
    assert!(quiet.hides(&p("a/b.ogg")) && !quiet.hides(&p("a/b.png")));
    for bad in ["", "/a", "a//b", "../a"] {
        assert!(quiet.clone().hide(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn every_copy_of_a_file_can_be_read() {
    let mut stack = packs();
    let copies = |stack: &LayeredSource, path: &str| -> Vec<String> {
        let mut server = AssetServer::new();
        server.mount("game", Arc::new(stack.clone())).unwrap();
        let copies = server.read_all(format!("game/{path}")).unwrap();
        for copy in &copies {
            assert_eq!(copy.layer, text(&copy.bytes));
        }
        copies.into_iter().map(|copy| copy.layer).collect()
    };
    assert_eq!(copies(&stack, "lang/en.json"), ["base", "a", "b"]);
    assert_eq!(copies(&stack, "textures/block/dirt.png"), ["base"]);
    assert_eq!(copies(&stack, "textures/block/old_brick.png"), [""; 0]);
    assert_eq!(copies(&stack, "nothing"), [""; 0]);

    // A layer's own copy stays when it hides those below it. So does a stack
    // in a stack.
    let mods = LayeredSource::from_layers(
        "mods",
        [
            Layer::new("m1", source("m1", &["lang/en.json"])),
            Layer::new("m2", source("m2", &["lang/en.json"])),
        ],
    );
    stack.push_layer(Layer::new("mods", Arc::new(mods)).hide("lang/**").unwrap());
    assert_eq!(copies(&stack, "lang/en.json"), ["m1", "m2"]);
    assert_eq!(stack.read(&p("lang/en.json")).unwrap(), b"m2");

    // Without a stack there is one copy at most, and limits hold for each.
    let mut server = AssetServer::new();
    server.mount("one", source("plain", &["x"])).unwrap();
    assert_eq!(server.read_all("one/x").unwrap()[0].layer, "plain");
    assert_eq!(server.read_all("one/y").unwrap(), []);
    let error = server.read_all_limited("one/x", 4).unwrap_err();
    assert_eq!(error.kind(), AssetErrorKind::Budget);
    let error = server.read_all("x").unwrap_err();
    assert_eq!(error.kind(), AssetErrorKind::NotMounted);
}

#[test]
fn listing_covers_all_mounts_like_reading_does() {
    let mut server = AssetServer::new();
    let root = source("root", &["a.txt", "ui/x.txt", "ui/deep/y.txt", "ui2/z.txt"]);
    server.mount("", root).unwrap();
    server
        .mount("ui/deep", source("deep", &["new.txt", "sub/more.txt"]))
        .unwrap();
    let list = |folder: &str, recursive: bool| {
        let paths = server.list(folder, recursive).unwrap();
        assert!(paths.iter().all(|path| server.exists(path)));
        paths.iter().map(|p| p.to_string()).collect::<Vec<_>>()
    };
    // `ui/deep/y.txt` is behind the other mount.
    let deep = ["ui/deep/new.txt", "ui/deep/sub/more.txt"];
    let all = ["a.txt", deep[0], deep[1], "ui/x.txt", "ui2/z.txt"];
    assert_eq!(list("", true), all);
    assert_eq!(list("", false), ["a.txt"]);
    assert_eq!(list("ui", true), all[1..4]);
    assert_eq!(list("ui", false), ["ui/x.txt"]);
    assert_eq!(list("ui/deep", true), deep);
    assert_eq!(list("ui/deep/sub", false), [deep[1]]);
    assert_eq!(list("ui/x.txt", true), [""; 0]);
    assert_eq!(list("nowhere", true), [""; 0]);
    assert!(server.list("../x", true).is_err());

    // A source that can't list says so, but only where it matters.
    struct Blind;
    impl AssetSource for Blind {
        fn name(&self) -> &str {
            "blind"
        }
        fn read(&self, _: &AssetPath) -> Result<Vec<u8>, AssetError> {
            Ok(Vec::new())
        }
    }
    server.remount("", Arc::new(Blind)).unwrap();
    let error = server.list("", true).unwrap_err();
    assert_eq!(error.kind(), AssetErrorKind::Unsupported);
    assert!(error.to_string().contains("blind"));
    assert_eq!(names(&server.list("ui/deep", true).unwrap()), deep);
}

#[test]
fn a_directory_lists_what_it_can_read() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("root");
    std::fs::create_dir_all(root.join("a/b/c")).unwrap();
    std::fs::create_dir_all(root.join("empty")).unwrap();
    std::fs::create_dir_all(directory.path().join("outside")).unwrap();
    std::fs::write(directory.path().join("outside/secret"), "").unwrap();
    for file in ["z", "a/1", "a/b/2", "a/b/c/3"] {
        std::fs::write(root.join(file), "").unwrap();
    }
    let source = FileSource::new(&root).unwrap();
    let list = |folder: Option<&str>, recursive| {
        let paths = source.list(folder.map(p).as_ref(), recursive).unwrap();
        assert!(paths.iter().all(|path| source.exists(path)));
        paths.iter().map(|p| p.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(list(None, true), ["a/1", "a/b/2", "a/b/c/3", "z"]);
    assert_eq!(list(None, false), ["z"]);
    assert_eq!(list(Some("a/b"), true), ["a/b/2", "a/b/c/3"]);
    assert_eq!(list(Some("a/b"), false), ["a/b/2"]);
    for nothing in ["empty", "missing", "z"] {
        assert_eq!(list(Some(nothing), true), [""; 0]);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        // Links work inside the root, never out of it, and loops end.
        symlink(root.join("a/b"), root.join("link")).unwrap();
        symlink(&root, root.join("a/up")).unwrap();
        symlink(directory.path().join("outside"), root.join("out")).unwrap();
        symlink("nowhere", root.join("broken")).unwrap();
        std::fs::write(root.join("bad:name"), "").unwrap();
        let expected = ["a/1", "a/b/2", "a/b/c/3", "link/2", "link/c/3", "z"];
        assert_eq!(list(None, true), expected);
        assert_eq!(list(Some("out"), true), [""; 0]);
        let folders = |folder: Option<&str>| {
            let found = source.folders(folder.map(p).as_ref()).unwrap();
            found.iter().map(|p| p.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(folders(None), ["a", "empty", "link"]);
        assert_eq!(folders(Some("link")), ["link/c"]);
        assert_eq!(folders(Some("out")), [""; 0]);
        assert_eq!(folders(Some("missing")), [""; 0]);

        // The same for single files, by every question about them.
        symlink(root.join("z"), root.join("in.txt")).unwrap();
        let outside = directory.path().join("outside/secret");
        symlink(outside, root.join("out.txt")).unwrap();
        for file in ["in.txt", "link/2", "a/up/z"] {
            source.read(&p(file)).unwrap();
            assert!(source.exists(&p(file)) && source.stamp(&p(file)).is_some());
        }
        for (file, kind) in [
            ("out.txt", AssetErrorKind::InvalidPath),
            ("out/secret", AssetErrorKind::InvalidPath),
            ("out", AssetErrorKind::InvalidPath),
            ("broken", AssetErrorKind::NotFound),
            ("a", AssetErrorKind::NotFound),
            ("a/missing", AssetErrorKind::NotFound),
        ] {
            assert_eq!(source.read(&p(file)).unwrap_err().kind(), kind, "{file}");
            assert!(!source.exists(&p(file)) && source.stamp(&p(file)).is_none());
        }

        // A layer has no file behind such a link, so the one below counts.
        let mut stack = LayeredSource::new("game");
        stack.push("base", self::source("base", &["out.txt"]));
        stack.push("disk", Arc::new(source.clone()));
        assert_eq!(text(&stack.read(&p("out.txt")).unwrap()), "base");
        assert!(stack.stamp(&p("out.txt")).is_some());
    }
}

/// A file that is too large doesn't bring back the one that it replaces.
#[test]
fn a_file_that_cannot_be_read_still_covers_those_below() {
    let mut top = MemorySource::new("top");
    top.insert("a.txt", "a long text").unwrap();
    let mut stack = LayeredSource::new("game");
    stack.push("base", source("base", &["a.txt"]));
    stack.push("top", Arc::new(top));
    let error = stack.read_limited(&p("a.txt"), 5).unwrap_err();
    assert_eq!(error.kind(), AssetErrorKind::Budget);
}

/// Lines of every layer's copy, the highest layer's last.
struct Merged(Vec<String>);
impl Asset for Merged {}
struct MergeLoader;
impl AssetLoader for MergeLoader {
    type Asset = Merged;
    fn load(&self, context: &LoadContext<'_>) -> Result<Merged, AssetError> {
        let copies = context.copies(1000)?;
        assert_eq!(copies.last().unwrap().bytes, context.bytes());
        let lines = copies.iter().map(|copy| text(&copy.bytes).to_owned());
        Ok(Merged(lines.collect()))
    }
}

/// A merged file that goes on without the broken copies.
struct LenientLoader;
impl AssetLoader for LenientLoader {
    type Asset = Merged;
    fn reads_copies(&self) -> bool {
        true
    }
    fn load(&self, context: &LoadContext<'_>) -> Result<Merged, AssetError> {
        assert!(context.bytes().is_empty());
        let (_, extra) = context.each_copy_relative("extra.json", 8)?;
        let all = context.each_copy(8)?.into_iter().chain(extra);
        let lines = all.map(|copy| match copy.bytes {
            Ok(bytes) => text(&bytes).to_owned(),
            Err(error) => format!("{}: {:?}", copy.layer, error.kind()),
        });
        Ok(Merged(lines.collect()))
    }
}

#[test]
fn a_merge_can_go_on_without_broken_copies() {
    let file = |name: &str, text: &str| -> Arc<dyn AssetSource> {
        let mut source = MemorySource::new(format!("{name} source"));
        source.insert("lang/en.json", text).unwrap();
        Arc::new(source)
    };
    let mods = LayeredSource::from_layers(
        "mods",
        [
            Layer::new("m1", file("m1", "m1")),
            Layer::new("m2", file("m2", "far too long")),
        ],
    );
    let stack = |top: &str| {
        LayeredSource::from_layers(
            "game",
            [
                Layer::new("hidden", file("hidden", "far too long")),
                Layer::new("base", file("base", "base"))
                    .hide("lang/**")
                    .unwrap(),
                Layer::new("none", source("none", &["x"])),
                Layer::new("mods", Arc::new(mods.clone())),
                Layer::new("top", file("top", top)),
            ],
        )
    };
    let mut server = AssetServer::new();
    server.register(LenientLoader);
    server
        .mount("game", Arc::new(stack("far too long")))
        .unwrap();
    server.mount("", file("other", "other")).unwrap();

    let all = server.read_each("game/lang/en.json", 8).unwrap();
    let said: Vec<_> = all
        .iter()
        .map(|copy| {
            let bytes = copy.bytes.as_ref().map(|bytes| text(bytes));
            (&*copy.layer, &*copy.source, bytes.map_err(AssetError::kind))
        })
        .collect();
    let long = Err(AssetErrorKind::Budget);
    assert_eq!(
        said,
        [
            ("base", "base source", Ok("base")),
            ("m1", "m1 source", Ok("m1")),
            ("m2", "m2 source", long),
            ("top", "top source", long),
        ]
    );
    // The strict one still fails as a whole.
    let strict = server.read_all_limited("game/lang/en.json", 8);
    assert_eq!(strict.unwrap_err().kind(), AssetErrorKind::Budget);
    assert!(server.read_each("game/nothing", 8).unwrap().is_empty());
    assert_eq!(server.read_each("lang/en.json", 8).unwrap().len(), 1);
    assert!(server.read_each("../x", 8).is_err());

    let broken = server.load::<LenientLoader>("game/lang/en.json").unwrap();
    assert_eq!(broken.0, ["base", "m1", "m2: Budget", "top: Budget"]);
    let missing = server.load::<LenientLoader>("game/lang/de.json");
    assert_eq!(missing.err().unwrap().kind(), AssetErrorKind::NotFound);

    // A repaired copy counts, and so does one that wasn't there.
    server.remount("game", Arc::new(stack("top"))).unwrap();
    let fixed = server.load::<LenientLoader>("game/lang/en.json").unwrap();
    assert_eq!(fixed.0, ["base", "m1", "m2: Budget", "top"]);
    let mut stack = stack("top");
    stack.push("extra", source("more", &["lang/extra.json"]));
    server.remount("game", Arc::new(stack)).unwrap();
    let more = server.load::<LenientLoader>("game/lang/en.json").unwrap();
    assert_eq!(more.0.last().unwrap(), "more");
}

/// A texture with an optional file next to it.
struct Texture(String);
impl Asset for Texture {}
struct TextureLoader;
impl AssetLoader for TextureLoader {
    type Asset = Texture;
    fn load(&self, context: &LoadContext<'_>) -> Result<Texture, AssetError> {
        let meta = format!("{}.meta", context.path().file_name());
        let meta = match context.read_relative(&meta, 1000) {
            Ok((_, meta)) => text(&meta).to_owned(),
            Err(e) if e.kind() == AssetErrorKind::NotFound => "no meta".into(),
            Err(e) => return Err(e),
        };
        let bytes = text(context.bytes());
        Ok(Texture(format!("{bytes} with {meta}")))
    }
}

#[test]
fn a_changed_stack_reloads_only_what_it_touches() {
    let stack = packs();
    let mut server = AssetServer::new();
    server.register(BytesLoader).register(MergeLoader);
    server.mount("game", Arc::new(stack.clone())).unwrap();
    server.mount("", source("other", &["x"])).unwrap();
    let files = [
        "game/textures/block/dirt.png",
        "game/textures/block/stone.png",
        "x",
    ];
    let old: Vec<_> = files.map(|f| server.load::<BytesLoader>(f).unwrap()).into();
    let lang = server.load::<MergeLoader>("game/lang/en.json").unwrap();
    assert_eq!(lang.0, ["base", "a", "b"]);

    // The same stack again changes nothing, not even the revision.
    let revision = server.revision();
    let report = server.remount("game", Arc::new(stack.clone())).unwrap();
    assert_eq!((report.paths.len(), report.revision), (0, revision));

    // Without pack A: its stone goes, and its lines in the middle of the
    // merged table, though the highest copy is still the same.
    let mut next = server.layers("game").unwrap().clone();
    assert!(next.remove("a"));
    let report = server.remount("game", Arc::new(next)).unwrap();
    assert_eq!(
        names(&report.paths),
        ["game/lang/en.json", "game/textures/block/stone.png"]
    );
    assert_eq!(server.revision(), revision + 1);
    let lang = server.load::<MergeLoader>("game/lang/en.json").unwrap();
    assert_eq!(lang.0, ["base", "b"]);
    let now = files.map(|f| server.load::<BytesLoader>(f).unwrap());
    assert_eq!(old[0].id(), now[0].id());
    assert_eq!(old[2].id(), now[2].id());
    assert_eq!((text(&old[1]), text(&now[1])), ("a", "base"));

    // Another order.
    let mut next = stack.clone();
    next.layers_mut().swap(0, 1);
    server.remount("game", Arc::new(stack)).unwrap();
    server.load::<BytesLoader>(files[1]).unwrap();
    server.load::<BytesLoader>(files[0]).unwrap();
    let report = server.remount("game", Arc::new(next)).unwrap();
    assert_eq!(names(&report.paths), [files[1]]);
    assert_eq!(text(&server.load::<BytesLoader>(files[1]).unwrap()), "base");

    // A new mount over a part of another counts too, and so does a plain
    // source in the place of a stack.
    let over = source("over", &["dirt.png"]);
    let report = server.remount("game/textures/block", over).unwrap();
    assert_eq!(names(&report.paths), files[..2]);
    let report = server.remount("", source("other", &["x"])).unwrap();
    assert_eq!(names(&report.paths), ["x"]);
    assert!(server.layers("").is_none());
    assert!(server.layers("nothing here").is_none());
}

/// A page with a picture from a pack.
struct PageLoader;
impl AssetLoader for PageLoader {
    type Asset = Texture;
    fn load(&self, context: &LoadContext<'_>) -> Result<Texture, AssetError> {
        let (_, picture) = context.read_relative("packs/b.png", 1000)?;
        Ok(Texture(text(&picture).to_owned()))
    }
}

#[test]
fn a_mount_over_part_of_another_reloads_what_it_covers() {
    let base = source("base", &["page", "packs/b.png", "packs/c.png", "x"]);
    let mut server = AssetServer::new();
    server.register(BytesLoader).register(PageLoader);
    server.mount("", base).unwrap();
    let files = ["packs/b.png", "packs/c.png", "x"];
    let old = files.map(|f| server.load::<BytesLoader>(f).unwrap());
    let page = server.load::<PageLoader>("page").unwrap();
    let revision = server.revision();

    // Nothing that is loaded comes from there.
    server.mount("sounds", source("s", &["hit.ogg"])).unwrap();
    assert_eq!(server.revision(), revision);
    // Refused, so nothing changes.
    let again = server.mount("sounds", source("s2", &["hit.ogg"]));
    assert_eq!(again.unwrap_err().kind(), AssetErrorKind::DuplicateMount);
    assert_eq!(server.revision(), revision);

    server
        .mount("packs", source("over", &["b.png", "c.png"]))
        .unwrap();
    assert_eq!(server.revision(), revision + 1);
    assert!(!server.is_cached("page"), "it was made from one of them");
    assert_eq!(server.load::<PageLoader>("page").unwrap().0, "over");
    let now = files.map(|f| server.load::<BytesLoader>(f).unwrap());
    assert_eq!([0, 1, 2].map(|i| text(&now[i])), ["over", "over", "base"]);
    assert_eq!((text(&old[0]), &*page.0), ("base", "base"), "handles stay");
    assert_ne!(old[0].id(), now[0].id());
    assert_eq!(old[2].id(), now[2].id());
}

#[test]
fn assets_follow_their_dependencies_across_a_remount() {
    let base = Layer::new("base", source("base", &["a.png", "b.png", "b.png.meta"]));
    let meta_a = Layer::new("ma", source("ma", &["a.png.meta"]));
    let meta_b = Layer::new("mb", source("mb", &["b.png.meta"]));
    let mount = |layers: &[&Layer]| -> Arc<dyn AssetSource> {
        let layers = layers.iter().copied().cloned();
        Arc::new(LayeredSource::from_layers("game", layers))
    };
    let mut server = AssetServer::new();
    server.register(TextureLoader);
    server.mount("", mount(&[&base])).unwrap();
    let load = |server: &mut AssetServer| {
        ["a.png", "b.png"].map(|f| server.load::<TextureLoader>(f).unwrap().0.clone())
    };
    assert_eq!(load(&mut server), ["base with no meta", "base with base"]);
    // A file the loader looked for in vain now exists.
    let report = server.remount("", mount(&[&base, &meta_a])).unwrap();
    assert_eq!(names(&report.paths), ["a.png", "a.png.meta"]);
    assert_eq!(load(&mut server), ["base with ma", "base with base"]);
    // A dependency comes from elsewhere, another is gone.
    let report = server.remount("", mount(&[&base, &meta_b])).unwrap();
    let all = ["a.png", "a.png.meta", "b.png", "b.png.meta"];
    assert_eq!(names(&report.paths), all);
    assert_eq!(load(&mut server), ["base with no meta", "base with mb"]);
}

#[cfg(feature = "async")]
#[test]
fn the_worker_changes_packs_too() {
    use quasar_assets::{AsyncAssetServer, AsyncConfig};
    use std::time::Duration;
    const LONG: Duration = Duration::from_secs(20);
    let stack = packs();
    let mut server = AssetServer::new();
    server.register(BytesLoader);
    server.mount("", Arc::new(stack.clone())).unwrap();
    let server = AsyncAssetServer::new(server, AsyncConfig::default()).unwrap();
    let stone = "textures/block/stone.png";
    let mut load = server.load::<BytesLoader>(stone).unwrap();
    assert_eq!(text(&load.wait(LONG).unwrap().unwrap().handle), "a");
    let mut next = stack;
    next.remove("a");
    let mut remount = server
        .run(move |server| server.remount("", Arc::new(next)))
        .unwrap();
    let report = remount.wait(LONG).unwrap().unwrap().unwrap();
    assert_eq!(names(&report.paths), [stone]);
    let mut listed = server.run(|server| server.list("lang", true)).unwrap();
    assert_eq!(listed.wait(LONG).unwrap().unwrap().unwrap().len(), 1);
    // The answer comes once.
    assert!(listed.wait(LONG).unwrap().is_err());
}

#[cfg(feature = "hot-reload")]
#[test]
fn the_directories_of_all_layers_are_watched() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let files = |d: &tempfile::TempDir| Arc::new(FileSource::new(d.path()).unwrap());
    let mut inner = LayeredSource::new("mods");
    inner.push("b", files(&b));
    let mut stack = LayeredSource::new("game");
    stack.push("memory", source("memory", &["x"]));
    stack.push("a", files(&a)).push("mods", Arc::new(inner));
    let mut server = AssetServer::new();
    server.mount("game", Arc::new(stack)).unwrap();
    let expected = [&a, &b].map(|d| ("game".to_owned(), std::fs::canonicalize(d.path()).unwrap()));
    assert_eq!(server.watch_roots(), expected);
}
