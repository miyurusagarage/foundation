use std::{
    ffi::{CString, c_void},
    path::{Path, PathBuf},
    ptr,
};

use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFRelease, CFTypeRef, OSStatus, TCFType},
    string::{CFString, CFStringRef},
};
use security_framework::{base::Error, os::macos::passwords::find_generic_password};

type SecAccessRef = *mut c_void;
type SecTrustedApplicationRef = *mut c_void;
type SecKeychainItemRef = *mut c_void;

unsafe extern "C" {
    fn SecTrustedApplicationCreateFromPath(
        path: *const std::ffi::c_char,
        application: *mut SecTrustedApplicationRef,
    ) -> OSStatus;
    fn SecAccessCreate(
        descriptor: CFStringRef,
        trusted_list: CFArrayRef,
        access: *mut SecAccessRef,
    ) -> OSStatus;
    fn SecKeychainItemSetAccess(item: SecKeychainItemRef, access: SecAccessRef) -> OSStatus;
}

pub fn allow_docket_executables(service: &str, account: &str) -> Result<(), String> {
    let (_, item) = find_generic_password(None, service, account)
        .map_err(|error| format!("failed to find the stored credential: {error}"))?;
    let mut applications: Vec<CFTypeRef> = Vec::new();

    let mut current = ptr::null_mut();
    security_result(
        unsafe { SecTrustedApplicationCreateFromPath(ptr::null(), &mut current) },
        "failed to authorize the current Docket executable",
    )?;
    applications.push(current.cast_const());

    if let Some(sibling) = docket_sibling_executable()? {
        let path = CString::new(path_bytes(&sibling))
            .map_err(|_| "Docket executable path contains a null byte".to_string())?;
        let mut application = ptr::null_mut();
        security_result(
            unsafe { SecTrustedApplicationCreateFromPath(path.as_ptr(), &mut application) },
            "failed to authorize Docket's companion executable",
        )?;
        applications.push(application.cast_const());
    }

    let trusted = CFArray::from_copyable(&applications);
    let descriptor = CFString::new("Docket model credentials");
    let mut access = ptr::null_mut();
    let access_result = security_result(
        unsafe {
            SecAccessCreate(
                descriptor.as_concrete_TypeRef(),
                trusted.as_concrete_TypeRef(),
                &mut access,
            )
        },
        "failed to create Docket's Keychain access policy",
    );
    if let Err(error) = access_result {
        release_applications(&applications);
        return Err(error);
    }

    let result = security_result(
        unsafe { SecKeychainItemSetAccess(item.as_concrete_TypeRef().cast(), access) },
        "failed to apply Docket's Keychain access policy",
    );
    unsafe { CFRelease(access.cast()) };
    release_applications(&applications);
    result
}

fn docket_sibling_executable() -> Result<Option<PathBuf>, String> {
    let current = std::env::current_exe()
        .map_err(|error| format!("failed to locate the current Docket executable: {error}"))?;
    let sibling_name = match current.file_name().and_then(|name| name.to_str()) {
        Some("foundation") => "docket-mcp",
        Some("docket-mcp") => "foundation",
        _ => return Ok(None),
    };
    let sibling = current.with_file_name(sibling_name);
    Ok(sibling.is_file().then_some(sibling))
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes()
}

fn release_applications(applications: &[CFTypeRef]) {
    for application in applications {
        unsafe { CFRelease(*application) };
    }
}

fn security_result(status: OSStatus, context: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{context}: {}", Error::from_code(status)))
    }
}
