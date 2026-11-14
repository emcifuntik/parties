//! The binary interface declared in `ffi` against the headers of AMF SDK
//! 1.5.0.
//!
//! `vectors/vtables.txt` lists, for every table of function pointers the
//! headers declare in C (`AMF...Vtbl`), its slots in order.
//! `vectors/iids.txt` lists the interface identifiers of the C++ classes.
//! Both were extracted from the headers by a script, not typed by hand, so
//! they check the hand-written declarations independently.

use core::mem::{align_of, offset_of, size_of};
use std::collections::HashMap;

use parties_amf::ffi::{self, AMFGuid};

const POINTER: usize = size_of::<usize>();

/// Table name to slot names, from `vectors/vtables.txt`.
fn header_tables() -> HashMap<String, Vec<String>> {
    let mut tables: HashMap<String, Vec<String>> = HashMap::new();
    let mut current = String::new();
    for line in include_str!("vectors/vtables.txt").lines() {
        if let Some(slot) = line.strip_prefix("  ") {
            let (index, name) = slot.split_once(' ').expect("index and name");
            let slots = tables.get_mut(&current).expect("a table before its slots");
            assert_eq!(index.parse::<usize>().expect("an index"), slots.len());
            slots.push(name.to_owned());
        } else {
            let (name, count) = line.split_once(' ').expect("name and count");
            current = name.to_owned();
            tables.insert(
                current.clone(),
                Vec::with_capacity(count.parse().expect("a count")),
            );
        }
    }
    tables
}

/// Checks one Rust table: its size, and that every slot sits where the header
/// puts the slot of that name.
///
/// `parts` are the `OWN_SLOTS` of the table and of its bases. `reordered`
/// lists slots whose position is known to differ from the C declaration, with
/// the index they must have instead.
fn check(
    tables: &HashMap<String, Vec<String>>,
    name: &str,
    size: usize,
    parts: &[&[(&str, usize)]],
    reordered: &[(&str, usize)],
) {
    let header = tables
        .get(name)
        .unwrap_or_else(|| panic!("{name} is not in the header list"));
    assert_eq!(size, header.len() * POINTER, "{name}: size");
    let mut seen = vec![false; header.len()];
    for &(slot, offset) in parts.iter().copied().flatten() {
        assert_eq!(offset % POINTER, 0, "{name}::{slot}: alignment");
        let index = offset / POINTER;
        match reordered
            .iter()
            .find(|(reordered_slot, _)| *reordered_slot == slot)
        {
            Some(&(_, expected)) => assert_eq!(index, expected, "{name}::{slot}: reordered slot"),
            None => assert_eq!(header[index], slot, "{name}: slot {index}"),
        }
        assert!(!seen[index], "{name}: slot {index} declared twice");
        seen[index] = true;
    }
    assert!(
        seen.iter().all(|&seen| seen),
        "{name}: every slot is declared"
    );
}

/// The Microsoft C++ ABI stores adjacent overloads of one virtual function in
/// reverse order of declaration, so the two `GetPropertyInfo` overloads are
/// swapped against the C declaration. `tests/hardware.rs` confirms it on a
/// driver.
const PROPERTY_INFO_ORDER: [(&str, usize); 2] =
    [("GetPropertyInfo", 14), ("GetPropertyInfoAt", 15)];

#[test]
fn tables_match_the_c_declarations_of_the_headers() {
    let tables = header_tables();
    let interface = ffi::AMFInterfaceVtbl::OWN_SLOTS;
    let storage = ffi::AMFPropertyStorageVtbl::OWN_SLOTS;
    let storage_ex = ffi::AMFPropertyStorageExVtbl::OWN_SLOTS;
    let data = ffi::AMFDataVtbl::OWN_SLOTS;
    let context = ffi::AMFContextVtbl::OWN_SLOTS;
    let context1 = ffi::AMFContext1Vtbl::OWN_SLOTS;

    macro_rules! table {
        ($name:ident, [$($part:expr),*]) => {
            table!($name, [$($part),*], &[])
        };
        ($name:ident, [$($part:expr),*], $reordered:expr) => {
            check(
                &tables,
                stringify!($name),
                size_of::<ffi::$name>(),
                &[$($part,)* ffi::$name::OWN_SLOTS],
                $reordered,
            )
        };
    }

    table!(AMFInterfaceVtbl, []);
    table!(AMFPropertyStorageObserverVtbl, []);
    table!(AMFPropertyStorageVtbl, [interface]);
    table!(
        AMFPropertyStorageExVtbl,
        [interface, storage],
        &PROPERTY_INFO_ORDER
    );
    table!(AMFDataVtbl, [interface, storage]);
    table!(AMFBufferObserverVtbl, []);
    table!(AMFBufferVtbl, [interface, storage, data]);
    table!(AMFPlaneVtbl, [interface]);
    table!(AMFSurfaceObserverVtbl, []);
    table!(AMFSurfaceVtbl, [interface, storage, data]);
    table!(AMFContextVtbl, [interface, storage]);
    table!(AMFContext1Vtbl, [interface, storage, context]);
    table!(AMFContext2Vtbl, [interface, storage, context, context1]);
    table!(AMFFactoryVtbl, []);
    table!(AMFTraceWriterVtbl, []);
    table!(AMFTraceVtbl, []);
    table!(AMFDebugVtbl, []);
    table!(AMFDataAllocatorCBVtbl, [interface]);
    table!(AMFComponentOptimizationCallbackVtbl, []);
    table!(
        AMFComponentVtbl,
        [interface, storage, storage_ex],
        &PROPERTY_INFO_ORDER
    );
    table!(AMFIOCapsVtbl, [interface]);
    table!(AMFCapsVtbl, [interface, storage]);
}

#[test]
fn the_slots_the_crate_calls_are_where_the_headers_put_them() {
    // Spelled out for the calls that matter most, so that a reader can check
    // them against the header without the vector file.
    assert_eq!(offset_of!(ffi::AMFInterfaceVtbl, release), POINTER);
    assert_eq!(
        offset_of!(ffi::AMFPropertyStorageVtbl, set_property),
        3 * POINTER
    );
    assert_eq!(
        offset_of!(ffi::AMFPropertyStorageVtbl, get_property),
        4 * POINTER
    );
    assert_eq!(offset_of!(ffi::AMFDataVtbl, convert), 15 * POINTER);
    assert_eq!(offset_of!(ffi::AMFDataVtbl, set_pts), 19 * POINTER);
    assert_eq!(offset_of!(ffi::AMFBufferVtbl, get_native), 25 * POINTER);
    assert_eq!(offset_of!(ffi::AMFSurfaceVtbl, get_plane), 26 * POINTER);
    assert_eq!(offset_of!(ffi::AMFPlaneVtbl, get_h_pitch), 10 * POINTER);
    assert_eq!(offset_of!(ffi::AMFContextVtbl, terminate), 13 * POINTER);
    assert_eq!(offset_of!(ffi::AMFContextVtbl, init_dx11), 18 * POINTER);
    assert_eq!(offset_of!(ffi::AMFContextVtbl, alloc_buffer), 43 * POINTER);
    assert_eq!(offset_of!(ffi::AMFContextVtbl, alloc_surface), 44 * POINTER);
    assert_eq!(
        offset_of!(ffi::AMFContextVtbl, create_surface_from_dx11_native),
        49 * POINTER
    );
    assert_eq!(offset_of!(ffi::AMFContext2Vtbl, init_dx12), 65 * POINTER);
    assert_eq!(
        offset_of!(ffi::AMFContext2Vtbl, create_surface_from_dx12_native),
        69 * POINTER
    );
    assert_eq!(offset_of!(ffi::AMFComponentVtbl, init), 17 * POINTER);
    assert_eq!(offset_of!(ffi::AMFComponentVtbl, terminate), 19 * POINTER);
    assert_eq!(
        offset_of!(ffi::AMFComponentVtbl, submit_input),
        22 * POINTER
    );
    assert_eq!(
        offset_of!(ffi::AMFComponentVtbl, query_output),
        23 * POINTER
    );
    assert_eq!(offset_of!(ffi::AMFComponentVtbl, get_caps), 26 * POINTER);
    assert_eq!(offset_of!(ffi::AMFFactoryVtbl, create_component), POINTER);
    assert_eq!(offset_of!(ffi::AMFFactoryVtbl, get_trace), 5 * POINTER);
    assert_eq!(offset_of!(ffi::AMFTraceVtbl, register_writer), 16 * POINTER);
}

#[test]
fn an_object_is_one_pointer_to_its_table() {
    assert_eq!(size_of::<ffi::AMFInterface>(), POINTER);
    assert_eq!(size_of::<ffi::AMFContext>(), POINTER);
    assert_eq!(size_of::<ffi::AMFComponent>(), POINTER);
    assert_eq!(size_of::<ffi::AMFSurface>(), POINTER);
    assert_eq!(size_of::<ffi::AMFTraceWriter>(), POINTER);
    assert_eq!(offset_of!(ffi::AMFInterface, vtbl), 0);
}

#[test]
fn interface_identifiers_match_the_headers() {
    let rust: HashMap<&str, AMFGuid> = HashMap::from([
        ("AMFInterface", ffi::IID_AMF_INTERFACE),
        ("AMFPropertyStorage", ffi::IID_AMF_PROPERTY_STORAGE),
        ("AMFPropertyStorageEx", ffi::IID_AMF_PROPERTY_STORAGE_EX),
        ("AMFData", ffi::IID_AMF_DATA),
        ("AMFBuffer", ffi::IID_AMF_BUFFER),
        ("AMFPlane", ffi::IID_AMF_PLANE),
        ("AMFSurface", ffi::IID_AMF_SURFACE),
        ("AMFContext", ffi::IID_AMF_CONTEXT),
        ("AMFContext1", ffi::IID_AMF_CONTEXT1),
        ("AMFContext2", ffi::IID_AMF_CONTEXT2),
        ("AMFDataAllocatorCB", ffi::IID_AMF_DATA_ALLOCATOR_CB),
        ("AMFComponent", ffi::IID_AMF_COMPONENT),
        ("AMFComponentEx", ffi::IID_AMF_COMPONENT_EX),
    ]);
    let mut checked = 0;
    for line in include_str!("vectors/iids.txt").lines() {
        let mut parts = line.split(' ');
        let name = parts.next().expect("a name");
        let numbers: Vec<u32> = parts
            .map(|part| u32::from_str_radix(part, 16).expect("a hexadecimal number"))
            .collect();
        assert_eq!(numbers.len(), 11, "{name}");
        let Some(guid) = rust.get(name) else {
            // Interfaces the crate does not declare (AMFInput, AMFOutput).
            continue;
        };
        let expected = AMFGuid {
            data1: numbers[0],
            data2: numbers[1] as u16,
            data3: numbers[2] as u16,
            data4: core::array::from_fn(|index| numbers[3 + index] as u8),
        };
        assert_eq!(*guid, expected, "{name}");
        checked += 1;
    }
    assert_eq!(
        checked,
        rust.len(),
        "every identifier the crate declares is in the headers"
    );
}

#[test]
fn plain_structs_have_the_layout_of_the_headers() {
    // Platform.h
    assert_eq!(size_of::<AMFGuid>(), 16);
    assert_eq!(align_of::<AMFGuid>(), 4);
    assert_eq!(size_of::<ffi::AMFRect>(), 16);
    assert_eq!(size_of::<ffi::AMFSize>(), 8);
    assert_eq!(size_of::<ffi::AMFPoint>(), 8);
    assert_eq!(size_of::<ffi::AMFRate>(), 8);
    assert_eq!(size_of::<ffi::AMFRatio>(), 8);
    // Packed to one byte in the header.
    assert_eq!(size_of::<ffi::AMFColor>(), 4);
    assert_eq!(align_of::<ffi::AMFColor>(), 1);
    assert_eq!(size_of::<ffi::AMFFloatVector4D>(), 16);

    // Variant.h: a 4-byte tag, padding, and a union whose largest members
    // are 16 bytes and whose strictest alignment is that of a pointer or a
    // 64-bit integer.
    assert_eq!(size_of::<ffi::AMFVariantValue>(), 16);
    assert_eq!(align_of::<ffi::AMFVariantValue>(), 8);
    assert_eq!(size_of::<ffi::AMFVariantStruct>(), 24);
    assert_eq!(offset_of!(ffi::AMFVariantStruct, value), 8);
}

#[cfg(target_pointer_width = "64")]
#[test]
fn property_info_has_the_layout_of_the_cxx_struct() {
    // PropertyStorageEx.h, as C++ lays it out: the table pointer of the
    // virtual destructor, two string pointers, two 32-bit numbers, three
    // variants, a 32-bit number with padding, a pointer.
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, name), 8);
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, desc), 16);
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, type_), 24);
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, content_type), 28);
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, default_value), 32);
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, min_value), 56);
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, max_value), 80);
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, access_type), 104);
    assert_eq!(offset_of!(ffi::AMFPropertyInfo, enum_description), 112);
    assert_eq!(size_of::<ffi::AMFPropertyInfo>(), 120);
}

#[test]
fn wide_characters_have_the_width_of_the_platform() {
    #[cfg(windows)]
    assert_eq!(size_of::<ffi::WChar>(), 2);
    #[cfg(not(windows))]
    assert_eq!(size_of::<ffi::WChar>(), 4);
}
