//! Named shared memory that the host opens by the name in `buffer.add`:
//! a named file mapping on Windows (`Local\inocode-view-…`), `shm_open` on
//! macOS and Linux (`/iv-…`). The name is the only thing the host needs,
//! on every system.

fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    getrandom::getrandom(&mut buffer).expect("OS random numbers");
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub struct Shared {
    pub name: String,
    pointer: *mut u8,
    len: usize,
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

// The memory is written by one thread at a time: the UI thread.
unsafe impl Send for Shared {}

impl Shared {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.pointer, self.len) }
    }
}

#[cfg(windows)]
impl Shared {
    pub fn new(len: usize) -> Result<Self, String> {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, MapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE,
        };
        let name = format!("Local\\inocode-view-{}", random_hex(16));
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let size = len as u64;
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                (size >> 32) as u32,
                size as u32,
                wide.as_ptr(),
            );
            if handle.is_null() {
                return Err(format!("cannot make shared memory: {}", std::io::Error::last_os_error()));
            }
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, len);
            if view.Value.is_null() {
                let error = std::io::Error::last_os_error();
                CloseHandle(handle);
                return Err(format!("cannot map shared memory: {error}"));
            }
            Ok(Shared { name, pointer: view.Value.cast(), len, handle })
        }
    }
}

#[cfg(windows)]
impl Drop for Shared {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{UnmapViewOfFile, MEMORY_MAPPED_VIEW_ADDRESS};
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.pointer.cast() });
            CloseHandle(self.handle);
        }
    }
}

#[cfg(unix)]
impl Shared {
    pub fn new(len: usize) -> Result<Self, String> {
        let name = format!("/iv-{}", random_hex(8));
        let c_name = std::ffi::CString::new(name.clone()).expect("no NUL in the name");
        unsafe {
            let fd = libc::shm_open(c_name.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600);
            if fd < 0 {
                return Err(format!("cannot make shared memory: {}", std::io::Error::last_os_error()));
            }
            if libc::ftruncate(fd, len as libc::off_t) != 0 {
                let error = std::io::Error::last_os_error();
                libc::close(fd);
                libc::shm_unlink(c_name.as_ptr());
                return Err(format!("cannot size shared memory: {error}"));
            }
            let pointer = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            libc::close(fd);
            if pointer == libc::MAP_FAILED {
                let error = std::io::Error::last_os_error();
                libc::shm_unlink(c_name.as_ptr());
                return Err(format!("cannot map shared memory: {error}"));
            }
            Ok(Shared { name, pointer: pointer.cast(), len })
        }
    }
}

#[cfg(unix)]
impl Drop for Shared {
    fn drop(&mut self) {
        let c_name = std::ffi::CString::new(self.name.clone()).expect("no NUL in the name");
        unsafe {
            libc::munmap(self.pointer.cast(), self.len);
            libc::shm_unlink(c_name.as_ptr());
        }
    }
}
