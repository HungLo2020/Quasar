use quasar_pictures::{PackError, PackOptions, Packed, Packer, pack};

/// Numbers that look random and are the same every time.
fn sizes(seed: u64, count: usize, most: u32) -> Vec<(u32, u32)> {
    let mut state = seed;
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as u32 % most + 1
    };
    (0..count).map(|_| (next(), next())).collect()
}

/// All of them are there, in bounds, aligned, and no two closer than their
/// padding allows.
fn check(sizes: &[(u32, u32)], options: &PackOptions, packed: &Packed) {
    assert_eq!(packed.places.len(), sizes.len());
    let (width, height) = packed.size;
    assert!(width <= options.max.0 && height <= options.max.1);
    let align = u64::from(options.align.max(1));
    assert!(u64::from(width).is_multiple_of(align) && u64::from(height).is_multiple_of(align));
    let p = u64::from(options.padding);
    // Independently round both sides out to aligned cell boundaries. Checking
    // only visible pixels and nominal padding can miss overlap in a mip level.
    let rounded_padding = p.div_ceil(align) * align;
    let cells: Vec<_> = sizes
        .iter()
        .zip(&packed.places)
        .filter(|(size, _)| size.0 > 0 && size.1 > 0)
        .map(|(&(w, h), &(x, y))| {
            let (w, h, x, y) = (u64::from(w), u64::from(h), u64::from(x), u64::from(y));
            assert!(x.is_multiple_of(align) && y.is_multiple_of(align));
            assert!(x >= rounded_padding && y >= rounded_padding);
            let right = (x + w + p).div_ceil(align) * align;
            let bottom = (y + h + p).div_ceil(align) * align;
            assert!(right <= u64::from(width) && bottom <= u64::from(height));
            (x - rounded_padding, y - rounded_padding, right, bottom)
        })
        .collect();
    for (i, a) in cells.iter().enumerate() {
        for b in &cells[..i] {
            let apart = a.0 >= b.2 || b.0 >= a.2 || a.1 >= b.3 || b.1 >= a.3;
            assert!(apart, "{a:?} and {b:?} overlap");
        }
    }
}

#[test]
fn every_rectangle_gets_its_own_place() {
    for seed in 0..25 {
        let sizes = sizes(seed, 1 + seed as usize * 8, 1 + seed as u32 * 4);
        for (padding, align) in [(0, 1), (1, 1), (2, 4), (4, 16), (5, 3)] {
            let options = PackOptions {
                padding,
                align,
                ..Default::default()
            };
            let packed = pack(&sizes, &options).unwrap();
            check(&sizes, &options, &packed);
            assert_eq!(packed, pack(&sizes, &options).unwrap(), "the same again");
        }
    }
}

#[test]
fn little_room_is_wasted() {
    let used = |sizes: &[(u32, u32)]| {
        let packed = pack(sizes, &PackOptions::default()).unwrap();
        check(sizes, &PackOptions::default(), &packed);
        let area: u64 = sizes.iter().map(|s| u64::from(s.0) * u64::from(s.1)).sum();
        area as f64 / (f64::from(packed.size.0) * f64::from(packed.size.1))
    };
    assert_eq!(used(&[(16, 16); 256]), 1.0);
    // As in a block game: most are alike, and a few are larger.
    let mut blocks = vec![(16, 16); 900];
    blocks.extend([(32, 32); 40]);
    blocks.extend([(64, 64), (128, 64), (16, 48), (16, 48)]);
    assert!(used(&blocks) > 0.97, "{}", used(&blocks));
    for seed in 0..10 {
        let used = used(&sizes(seed, 300, 64));
        assert!(used > 0.88, "{used}");
    }
}

#[test]
fn what_does_not_fit_is_named() {
    let options = PackOptions {
        max: (64, 32),
        ..Default::default()
    };
    let packed = pack(&[(32, 32), (32, 32)], &options).unwrap();
    assert_eq!(packed.size, (64, 32), "filled to the last pixel");
    // Too wide, and too high, though the other side would do.
    let sizes = [(8, 8), (65, 1), (1, 33), (u32::MAX, u32::MAX)];
    let error = pack(&sizes, &options).unwrap_err();
    assert_eq!(error, PackError::TooLarge(vec![1, 2, 3]));
    assert!(error.to_string().contains("3 rectangles"), "{error}");
    let error = pack(&[(32, 32), (1, 1), (32, 32), (2, 2)], &options).unwrap_err();
    assert_eq!(error, PackError::NoRoom(vec![1, 3]));
    // The padding and the alignment need room as well.
    for (padding, align) in [(1, 1), (0, 48), (u32::MAX, 1), (0, u32::MAX)] {
        let options = PackOptions {
            padding,
            align,
            ..options
        };
        let error = pack(&[(64, 32)], &options).unwrap_err();
        assert_eq!(error, PackError::TooLarge(vec![0]));
    }
}

#[test]
fn nothing_takes_no_room() {
    let options = PackOptions {
        padding: 2,
        ..Default::default()
    };
    assert_eq!(pack(&[], &options), Ok(Packed::default()));
    let sizes = [(0, 5), (4, 4), (u32::MAX, 0)];
    let packed = pack(&sizes, &options).unwrap();
    assert_eq!((packed.size, packed.places[1]), ((8, 8), (2, 2)));
    let no_room = PackOptions {
        max: (0, 0),
        ..options
    };
    assert_eq!(pack(&sizes[..1], &no_room).unwrap().size, (0, 0));
    assert!(pack(&sizes, &no_room).is_err());
}

#[test]
fn a_page_fills_up_as_they_come() {
    let sizes = sizes(7, 4000, 24);
    let mut page = Packer::new(256, 256);
    let mut placed = Vec::new();
    for &(width, height) in &sizes {
        let before = page.used();
        match page.insert(width, height) {
            Some(place) => placed.push(((width, height), place)),
            None => assert_eq!(page.used(), before),
        }
    }
    let (sizes, places): (Vec<_>, Vec<_>) = placed.into_iter().unzip();
    let options = PackOptions {
        max: page.size(),
        ..Default::default()
    };
    let packed = Packed {
        size: page.used(),
        places,
    };
    check(&sizes, &options, &packed);
    let area: u32 = sizes.iter().map(|s| s.0 * s.1).sum();
    assert!(area > 256 * 256 * 85 / 100, "{area}");
    let mut edge = Packer::new(u32::MAX, u32::MAX);
    assert_eq!(edge.insert(u32::MAX, u32::MAX), Some((0, 0)));
    assert_eq!(edge.insert(1, 1), None);
}

#[test]
fn a_later_wider_rectangle_is_not_lost_in_a_tall_growth() {
    let limited = PackOptions {
        max: (4096, 4096),
        ..Default::default()
    };
    assert_eq!(
        pack(&[(8192, 16), (16, 8192), (4097, 4097)], &limited),
        Err(PackError::TooLarge(vec![0, 1, 2]))
    );
    for sizes in [
        [(128, 64), (256, 32)],
        [(2048, 2048), (3000, 1024)],
        [(2048, 2048), (1024, 1024)],
    ] {
        for mip in 0..=4 {
            let options = PackOptions {
                max: (4096, 4096),
                align: 1 << mip,
                ..Default::default()
            };
            let packed = pack(&sizes, &options).unwrap();
            check(&sizes, &options, &packed);
            // A consumer can round each axis up for a power-of-two texture
            // without exceeding this power-of-two limit.
            assert!(packed.size.0.next_power_of_two() <= options.max.0);
            assert!(packed.size.1.next_power_of_two() <= options.max.1);
        }
    }
}

#[test]
fn rejected_incremental_insert_leaves_the_next_placements_unchanged() {
    let mut page = Packer::new(64, 64);
    assert_eq!(page.insert(40, 30), Some((0, 0)));
    assert_eq!(page.insert(24, 10), Some((40, 0)));
    let mut control = page.clone();
    assert_eq!(page.insert(64, 50), None);
    assert_eq!(page.insert(65, 1), None);
    assert_eq!(page.used(), control.used());
    let mut fitted = 0;
    for (width, height) in [(24, 20), (20, 16), (40, 20), (1, 1)] {
        let actual = page.insert(width, height);
        assert_eq!(actual, control.insert(width, height));
        fitted += usize::from(actual.is_some());
        assert_eq!(page.used(), control.used());
    }
    assert!(fitted > 0);
}
