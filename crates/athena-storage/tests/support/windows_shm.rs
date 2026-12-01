use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr, slice,
};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, PAGE_READONLY,
};

pub(super) fn read(path: &Path) -> Vec<u8> {
    let file = File::open(path).unwrap();
    let len = usize::try_from(file.metadata().unwrap().len()).unwrap();
    assert!((1..=isize::MAX as usize).contains(&len));

    // The writer is idle at both fixture reads. A read-only view can observe
    // every byte despite the mandatory locks on portions of SQLite's WAL index.
    unsafe {
        let mapping = CreateFileMappingW(
            file.as_raw_handle(),
            ptr::null(),
            PAGE_READONLY,
            0,
            0,
            ptr::null(),
        );
        assert!(!mapping.is_null(), "{}", io::Error::last_os_error());
        let mapping = OwnedHandle::from_raw_handle(mapping);
        let view = MapViewOfFile(mapping.as_raw_handle(), FILE_MAP_READ, 0, 0, len);
        assert!(!view.Value.is_null(), "{}", io::Error::last_os_error());
        let bytes = slice::from_raw_parts(view.Value.cast::<u8>(), len).to_vec();
        assert_ne!(UnmapViewOfFile(view), 0, "{}", io::Error::last_os_error());
        bytes
    }
}
