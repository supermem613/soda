use std::ffi::{CStr, CString};
use std::marker;
use std::mem;
use std::path::{Path, PathBuf};
use std::ptr;
use std::str;
use std::sync::Arc;

use crate::util::{self, Binding};
use crate::{raw, Buf, ConfigLevel, Error, IntoCString};

/// A structure representing a git configuration key/value store
pub struct Config {
    raw: *mut raw::git_config,
}

/// A struct representing a certain entry owned by a `Config` instance.
///
/// An entry has a name, a value, and a level it applies to.
pub struct ConfigEntry<'cfg> {
    raw: *mut raw::git_config_entry,
    _marker: marker::PhantomData<&'cfg Config>,
    owned: bool,
}

/// An iterator over the `ConfigEntry` values of a `Config` structure.
///
/// Due to lifetime restrictions, `ConfigEntries` does not implement the
/// standard [`Iterator`] trait. It provides a [`next`] function which only
/// allows access to one entry at a time. [`for_each`] is available as a
/// convenience function.
///
/// [`next`]: ConfigEntries::next
/// [`for_each`]: ConfigEntries::for_each
///
/// # Example
///
/// ```
/// // Example of how to collect all entries.
/// use git2::Config;
///
/// let config = Config::new()?;
/// let iter = config.entries(None)?;
/// let mut entries = Vec::new();
/// iter
///     .for_each(|entry| {
///         let name = entry.name().unwrap().to_string();
///         let value = entry.value().unwrap_or("").to_string();
///         entries.push((name, value))
///     })?;
/// for entry in &entries {
///     println!("{} = {}", entry.0, entry.1);
/// }
/// # Ok::<(), git2::Error>(())
///
/// ```
pub struct ConfigEntries<'cfg> {
    raw: *mut raw::git_config_iterator,
    current: Option<ConfigEntry<'cfg>>,
    _marker: marker::PhantomData<&'cfg Config>,
}

impl Config {
    /// Allocate a new configuration object
    ///
    /// This object is empty, so you have to add a file to it before you can do
    /// anything with it.
    pub fn new() -> Result<Config, Error> {
        crate::init();
        let mut raw = ptr::null_mut();
        unsafe {
            try_call!(raw::git_config_new(&mut raw));
            Ok(Binding::from_raw(raw))
        }
    }

    /// Create a new config instance containing a single on-disk file
    pub fn open(path: &Path) -> Result<Config, Error> {
        crate::init();
        let mut raw = ptr::null_mut();
        // Normal file path OK (does not need Windows conversion).
        let path = path.into_c_string()?;
        unsafe {
            try_call!(raw::git_config_open_ondisk(&mut raw, path));
            Ok(Binding::from_raw(raw))
        }
    }

    /// Open the global, XDG and system configuration files
    ///
    /// Utility wrapper that finds the global, XDG and system configuration
    /// files and opens them into a single prioritized config object that can
    /// be used when accessing default config data outside a repository.
    pub fn open_default() -> Result<Config, Error> {
        crate::init();
        let mut raw = ptr::null_mut();
        unsafe {
            try_call!(raw::git_config_open_default(&mut raw));
            Ok(Binding::from_raw(raw))
        }
    }

    /// Locate the path to the global configuration file
    ///
    /// The user or global configuration file is usually located in
    /// `$HOME/.gitconfig`.
    ///
    /// This method will try to guess the full path to that file, if the file
    /// exists. The returned path may be used on any method call to load
    /// the global configuration file.
    ///
    /// This method will not guess the path to the XDG compatible config file
    /// (`.config/git/config`).
    pub fn find_global() -> Result<PathBuf, Error> {
        crate::init();
        let buf = Buf::new();
        unsafe {
            try_call!(raw::git_config_find_global(buf.raw()));
        }
        Ok(util::bytes2path(&buf).to_path_buf())
    }

    /// Locate the path to the system configuration file
    ///
    /// If /etc/gitconfig doesn't exist, it will look for `%PROGRAMFILES%`
    pub fn find_system() -> Result<PathBuf, Error> {
        crate::init();
        let buf = Buf::new();
        unsafe {
            try_call!(raw::git_config_find_system(buf.raw()));
        }
        Ok(util::bytes2path(&buf).to_path_buf())
    }

    /// Locate the path to the global XDG compatible configuration file
    ///
    /// The XDG compatible configuration file is usually located in
    /// `$HOME/.config/git/config`.
    pub fn find_xdg() -> Result<PathBuf, Error> {
        crate::init();
        let buf = Buf::new();
        unsafe {
            try_call!(raw::git_config_find_xdg(buf.raw()));
        }
        Ok(util::bytes2path(&buf).to_path_buf())
    }

    /// Add an on-disk config file instance to an existing config
    ///
    /// The on-disk file pointed at by path will be opened and parsed; it's
    /// expected to be a native Git config file following the default Git config
    /// syntax (see man git-config).
    ///
    /// Further queries on this config object will access each of the config
    /// file instances in order (instances with a higher priority level will be
    /// accessed first).
    pub fn add_file(&mut self, path: &Path, level: ConfigLevel, force: bool) -> Result<(), Error> {
        // Normal file path OK (does not need Windows conversion).
        let path = path.into_c_string()?;
        unsafe {
            try_call!(raw::git_config_add_file_ondisk(
                self.raw,
                path,
                level,
                ptr::null(),
                force
            ));
            Ok(())
        }
    }

    /// Attach read-only in-memory default entries at lowest precedence.
    ///
    /// Entries are registered strictly below `ProgramData` (raw level `0`), so
    /// any explicit Git config file or app-level override takes precedence,
    /// `open_level(ConfigLevel::App)` stays untouched, and writes continue to
    /// target the normal writable config backend without mutating `.git/config`.
    pub fn add_default_entries(&mut self, entries: &[(&str, &str)]) -> Result<(), Error> {
        let mut owned = Vec::with_capacity(entries.len());
        for (name, value) in entries {
            let normalized_key = normalize_config_key(name);
            owned.push(MemoryConfigEntry {
                name: CString::new(normalized_key.as_str())?,
                normalized_key,
                value: CString::new(*value)?,
            });
        }
        let backend = create_memory_backend(Arc::new(owned))?;
        let backend_ptr = Box::into_raw(backend);
        // Raw level 0 sits strictly below GIT_CONFIG_LEVEL_PROGRAMDATA (1),
        // giving lowest read precedence without colliding with any ConfigLevel.
        let rc = unsafe {
            raw::git_config_add_backend(
                self.raw,
                backend_ptr.cast::<raw::git_config_backend>(),
                DEFAULT_MEMORY_BACKEND_LEVEL,
                ptr::null(),
                1,
            )
        };
        if rc < 0 {
            unsafe {
                drop(Box::from_raw(backend_ptr));
            }
            return Err(Error::last_error(rc));
        }
        Ok(())
    }

    /// Delete a config variable from the config file with the highest level
    /// (usually the local one).
    pub fn remove(&mut self, name: &str) -> Result<(), Error> {
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_delete_entry(self.raw, name));
            Ok(())
        }
    }

    /// Remove multivar config variables in the config file with the highest level (usually the
    /// local one).
    ///
    /// The regular expression is applied case-sensitively on the value.
    pub fn remove_multivar(&mut self, name: &str, regexp: &str) -> Result<(), Error> {
        let name = CString::new(name)?;
        let regexp = CString::new(regexp)?;
        unsafe {
            try_call!(raw::git_config_delete_multivar(self.raw, name, regexp));
        }
        Ok(())
    }

    /// Get the value of a boolean config variable.
    ///
    /// All config files will be looked into, in the order of their defined
    /// level. A higher level means a higher priority. The first occurrence of
    /// the variable will be returned here.
    pub fn get_bool(&self, name: &str) -> Result<bool, Error> {
        let mut out = 0 as libc::c_int;
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_get_bool(&mut out, &*self.raw, name));
        }
        Ok(out != 0)
    }

    /// Get the value of an integer config variable.
    ///
    /// All config files will be looked into, in the order of their defined
    /// level. A higher level means a higher priority. The first occurrence of
    /// the variable will be returned here.
    pub fn get_i32(&self, name: &str) -> Result<i32, Error> {
        let mut out = 0i32;
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_get_int32(&mut out, &*self.raw, name));
        }
        Ok(out)
    }

    /// Get the value of an integer config variable.
    ///
    /// All config files will be looked into, in the order of their defined
    /// level. A higher level means a higher priority. The first occurrence of
    /// the variable will be returned here.
    pub fn get_i64(&self, name: &str) -> Result<i64, Error> {
        let mut out = 0i64;
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_get_int64(&mut out, &*self.raw, name));
        }
        Ok(out)
    }

    /// Get the value of a string config variable.
    ///
    /// This is the same as `get_bytes` except that it may return `Err` if
    /// the bytes are not valid utf-8.
    ///
    /// For consistency reasons, this method can only be called on a [`snapshot`].
    /// An error will be returned otherwise.
    ///
    /// [`snapshot`]: `crate::Config::snapshot`
    pub fn get_str(&self, name: &str) -> Result<&str, Error> {
        str::from_utf8(self.get_bytes(name)?)
            .map_err(|_| Error::from_str("configuration value is not valid utf8"))
    }

    /// Get the value of a string config variable as a byte slice.
    ///
    /// For consistency reasons, this method can only be called on a [`snapshot`].
    /// An error will be returned otherwise.
    ///
    /// [`snapshot`]: `crate::Config::snapshot`
    pub fn get_bytes(&self, name: &str) -> Result<&[u8], Error> {
        let mut ret = ptr::null();
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_get_string(&mut ret, &*self.raw, name));
            Ok(crate::opt_bytes(self, ret).unwrap())
        }
    }

    /// Get the value of a string config variable as an owned string.
    ///
    /// All config files will be looked into, in the order of their
    /// defined level. A higher level means a higher priority. The
    /// first occurrence of the variable will be returned here.
    ///
    /// An error will be returned if the config value is not valid utf-8.
    pub fn get_string(&self, name: &str) -> Result<String, Error> {
        let ret = Buf::new();
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_get_string_buf(ret.raw(), self.raw, name));
        }
        str::from_utf8(&ret)
            .map(|s| s.to_string())
            .map_err(|_| Error::from_str("configuration value is not valid utf8"))
    }

    /// Get the value of a path config variable as an owned `PathBuf`.
    ///
    /// A leading '~' will be expanded to the global search path (which
    /// defaults to the user's home directory but can be overridden via
    /// [`raw::git_libgit2_opts`].
    ///
    /// All config files will be looked into, in the order of their
    /// defined level. A higher level means a higher priority. The
    /// first occurrence of the variable will be returned here.
    pub fn get_path(&self, name: &str) -> Result<PathBuf, Error> {
        let ret = Buf::new();
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_get_path(ret.raw(), self.raw, name));
        }
        Ok(crate::util::bytes2path(&ret).to_path_buf())
    }

    /// Get the ConfigEntry for a config variable.
    pub fn get_entry(&self, name: &str) -> Result<ConfigEntry<'_>, Error> {
        let mut ret = ptr::null_mut();
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_get_entry(&mut ret, self.raw, name));
            Ok(Binding::from_raw(ret))
        }
    }

    /// Iterate over all the config variables
    ///
    /// If `glob` is `Some`, then the iterator will only iterate over all
    /// variables whose name matches the pattern.
    ///
    /// The regular expression is applied case-sensitively on the normalized form of
    /// the variable name: the section and variable parts are lower-cased. The
    /// subsection is left unchanged.
    ///
    /// Due to lifetime restrictions, the returned value does not implement
    /// the standard [`Iterator`] trait. See [`ConfigEntries`] for more.
    ///
    /// # Example
    ///
    /// ```
    /// use git2::Config;
    ///
    /// let cfg = Config::new().unwrap();
    ///
    /// let mut entries = cfg.entries(None).unwrap();
    /// while let Some(entry) = entries.next() {
    ///     let entry = entry.unwrap();
    ///     println!("{} => {}", entry.name().unwrap(), entry.value().unwrap());
    /// }
    /// ```
    pub fn entries(&self, glob: Option<&str>) -> Result<ConfigEntries<'_>, Error> {
        let mut ret = ptr::null_mut();
        unsafe {
            match glob {
                Some(s) => {
                    let s = CString::new(s)?;
                    try_call!(raw::git_config_iterator_glob_new(&mut ret, &*self.raw, s));
                }
                None => {
                    try_call!(raw::git_config_iterator_new(&mut ret, &*self.raw));
                }
            }
            Ok(Binding::from_raw(ret))
        }
    }

    /// Iterate over the values of a multivar
    ///
    /// If `regexp` is `Some`, then the iterator will only iterate over all
    /// values which match the pattern.
    ///
    /// The regular expression is applied case-sensitively on the normalized form of
    /// the variable name: the section and variable parts are lower-cased. The
    /// subsection is left unchanged.
    ///
    /// Due to lifetime restrictions, the returned value does not implement
    /// the standard [`Iterator`] trait. See [`ConfigEntries`] for more.
    pub fn multivar(&self, name: &str, regexp: Option<&str>) -> Result<ConfigEntries<'_>, Error> {
        let mut ret = ptr::null_mut();
        let name = CString::new(name)?;
        let regexp = regexp.map(CString::new).transpose()?;
        unsafe {
            try_call!(raw::git_config_multivar_iterator_new(
                &mut ret, &*self.raw, name, regexp
            ));
            Ok(Binding::from_raw(ret))
        }
    }

    /// Open the global/XDG configuration file according to git's rules
    ///
    /// Git allows you to store your global configuration at `$HOME/.config` or
    /// `$XDG_CONFIG_HOME/git/config`. For backwards compatibility, the XDG file
    /// shouldn't be used unless the use has created it explicitly. With this
    /// function you'll open the correct one to write to.
    pub fn open_global(&mut self) -> Result<Config, Error> {
        let mut raw = ptr::null_mut();
        unsafe {
            try_call!(raw::git_config_open_global(&mut raw, self.raw));
            Ok(Binding::from_raw(raw))
        }
    }

    /// Build a single-level focused config object from a multi-level one.
    ///
    /// The returned config object can be used to perform get/set/delete
    /// operations on a single specific level.
    pub fn open_level(&self, level: ConfigLevel) -> Result<Config, Error> {
        let mut raw = ptr::null_mut();
        unsafe {
            try_call!(raw::git_config_open_level(&mut raw, &*self.raw, level));
            Ok(Binding::from_raw(raw))
        }
    }

    /// Set the value of a boolean config variable in the config file with the
    /// highest level (usually the local one).
    pub fn set_bool(&mut self, name: &str, value: bool) -> Result<(), Error> {
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_set_bool(self.raw, name, value));
        }
        Ok(())
    }

    /// Set the value of an integer config variable in the config file with the
    /// highest level (usually the local one).
    pub fn set_i32(&mut self, name: &str, value: i32) -> Result<(), Error> {
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_set_int32(self.raw, name, value));
        }
        Ok(())
    }

    /// Set the value of an integer config variable in the config file with the
    /// highest level (usually the local one).
    pub fn set_i64(&mut self, name: &str, value: i64) -> Result<(), Error> {
        let name = CString::new(name)?;
        unsafe {
            try_call!(raw::git_config_set_int64(self.raw, name, value));
        }
        Ok(())
    }

    /// Set the value of an multivar config variable in the config file with the
    /// highest level (usually the local one).
    ///
    /// The regular expression is applied case-sensitively on the value.
    pub fn set_multivar(&mut self, name: &str, regexp: &str, value: &str) -> Result<(), Error> {
        let name = CString::new(name)?;
        let regexp = CString::new(regexp)?;
        let value = CString::new(value)?;
        unsafe {
            try_call!(raw::git_config_set_multivar(self.raw, name, regexp, value));
        }
        Ok(())
    }

    /// Set the value of a string config variable in the config file with the
    /// highest level (usually the local one).
    pub fn set_str(&mut self, name: &str, value: &str) -> Result<(), Error> {
        let name = CString::new(name)?;
        let value = CString::new(value)?;
        unsafe {
            try_call!(raw::git_config_set_string(self.raw, name, value));
        }
        Ok(())
    }

    /// Create a snapshot of the configuration
    ///
    /// Create a snapshot of the current state of a configuration, which allows
    /// you to look into a consistent view of the configuration for looking up
    /// complex values (e.g. a remote, submodule).
    pub fn snapshot(&mut self) -> Result<Config, Error> {
        let mut ret = ptr::null_mut();
        unsafe {
            try_call!(raw::git_config_snapshot(&mut ret, self.raw));
            Ok(Binding::from_raw(ret))
        }
    }

    /// Parse a string as a bool.
    ///
    /// Interprets "true", "yes", "on", 1, or any non-zero number as true.
    /// Interprets "false", "no", "off", 0, or an empty string as false.
    pub fn parse_bool<S: IntoCString>(s: S) -> Result<bool, Error> {
        let s = s.into_c_string()?;
        let mut out = 0;
        crate::init();
        unsafe {
            try_call!(raw::git_config_parse_bool(&mut out, s));
        }
        Ok(out != 0)
    }

    /// Parse a string as an i32; handles suffixes like k, M, or G, and
    /// multiplies by the appropriate power of 1024.
    pub fn parse_i32<S: IntoCString>(s: S) -> Result<i32, Error> {
        let s = s.into_c_string()?;
        let mut out = 0;
        crate::init();
        unsafe {
            try_call!(raw::git_config_parse_int32(&mut out, s));
        }
        Ok(out)
    }

    /// Parse a string as an i64; handles suffixes like k, M, or G, and
    /// multiplies by the appropriate power of 1024.
    pub fn parse_i64<S: IntoCString>(s: S) -> Result<i64, Error> {
        let s = s.into_c_string()?;
        let mut out = 0;
        crate::init();
        unsafe {
            try_call!(raw::git_config_parse_int64(&mut out, s));
        }
        Ok(out)
    }
}

impl Binding for Config {
    type Raw = *mut raw::git_config;
    unsafe fn from_raw(raw: *mut raw::git_config) -> Config {
        Config { raw }
    }
    fn raw(&self) -> *mut raw::git_config {
        self.raw
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        unsafe { raw::git_config_free(self.raw) }
    }
}

impl<'cfg> ConfigEntry<'cfg> {
    /// Gets the name of this entry.
    pub fn name(&self) -> Result<&str, Error> {
        str::from_utf8(self.name_bytes()).map_err(|e| e.into())
    }

    /// Gets the name of this entry as a byte slice.
    pub fn name_bytes(&self) -> &[u8] {
        unsafe { crate::opt_bytes(self, (*self.raw).name).unwrap() }
    }

    /// Gets the value of this entry.
    ///
    /// # Panics
    ///
    /// Panics when no value is defined.
    pub fn value(&self) -> Result<&str, Error> {
        str::from_utf8(self.value_bytes()).map_err(|e| e.into())
    }

    /// Gets the value of this entry as a byte slice.
    ///
    /// # Panics
    ///
    /// Panics when no value is defined.
    pub fn value_bytes(&self) -> &[u8] {
        unsafe { crate::opt_bytes(self, (*self.raw).value).unwrap() }
    }

    /// Returns `true` when a value is defined otherwise `false`.
    ///
    /// No value defined is a short-hand to represent a Boolean `true`.
    pub fn has_value(&self) -> bool {
        unsafe { !(*self.raw).value.is_null() }
    }

    /// Gets the configuration level of this entry.
    pub fn level(&self) -> ConfigLevel {
        unsafe { ConfigLevel::from_raw((*self.raw).level) }
    }

    /// Depth of includes where this variable was found
    pub fn include_depth(&self) -> u32 {
        unsafe { (*self.raw).include_depth as u32 }
    }
}

impl<'cfg> Binding for ConfigEntry<'cfg> {
    type Raw = *mut raw::git_config_entry;

    unsafe fn from_raw(raw: *mut raw::git_config_entry) -> ConfigEntry<'cfg> {
        ConfigEntry {
            raw,
            _marker: marker::PhantomData,
            owned: true,
        }
    }
    fn raw(&self) -> *mut raw::git_config_entry {
        self.raw
    }
}

impl<'cfg> Binding for ConfigEntries<'cfg> {
    type Raw = *mut raw::git_config_iterator;

    unsafe fn from_raw(raw: *mut raw::git_config_iterator) -> ConfigEntries<'cfg> {
        ConfigEntries {
            raw,
            current: None,
            _marker: marker::PhantomData,
        }
    }
    fn raw(&self) -> *mut raw::git_config_iterator {
        self.raw
    }
}

impl<'cfg> ConfigEntries<'cfg> {
    /// Advances the iterator and returns the next value.
    ///
    /// Returns `None` when iteration is finished.
    pub fn next(&mut self) -> Option<Result<&ConfigEntry<'cfg>, Error>> {
        let mut raw = ptr::null_mut();
        drop(self.current.take());
        unsafe {
            try_call_iter!(raw::git_config_next(&mut raw, self.raw));
            let entry = ConfigEntry {
                owned: false,
                raw,
                _marker: marker::PhantomData,
            };
            self.current = Some(entry);
            Some(Ok(self.current.as_ref().unwrap()))
        }
    }

    /// Calls the given closure for each remaining entry in the iterator.
    pub fn for_each<F: FnMut(&ConfigEntry<'cfg>)>(mut self, mut f: F) -> Result<(), Error> {
        while let Some(entry) = self.next() {
            let entry = entry?;
            f(entry);
        }
        Ok(())
    }
}

impl<'cfg> Drop for ConfigEntries<'cfg> {
    fn drop(&mut self) {
        unsafe { raw::git_config_iterator_free(self.raw) }
    }
}

impl<'cfg> Drop for ConfigEntry<'cfg> {
    fn drop(&mut self) {
        if self.owned {
            unsafe { raw::git_config_entry_free(self.raw) }
        }
    }
}

const DEFAULT_MEMORY_BACKEND_LEVEL: raw::git_config_level_t = 0;
const MEMORY_BACKEND_TYPE: &[u8] = b"in-memory\0";

struct MemoryConfigEntry {
    normalized_key: String,
    name: CString,
    value: CString,
}

#[repr(C)]
struct MemoryConfigBackend {
    parent: raw::git_config_backend,
    entries: Arc<Vec<MemoryConfigEntry>>,
}

#[repr(C)]
struct OwnedMemoryConfigBackendEntry {
    parent: raw::git_config_backend_entry,
    // Keep the backing CString entries alive after the originating backend drops.
    _entries: Arc<Vec<MemoryConfigEntry>>,
}

#[repr(C)]
struct MemoryConfigIterator {
    parent: raw::git_config_iterator,
    _entries: Arc<Vec<MemoryConfigEntry>>,
    raw_entries: Vec<raw::git_config_backend_entry>,
    index: usize,
}

fn normalize_config_key(key: &str) -> String {
    match (key.find('.'), key.rfind('.')) {
        (Some(first), Some(last)) if first != last => {
            let mut normalized = String::with_capacity(key.len());
            normalized.push_str(&key[..first].to_ascii_lowercase());
            normalized.push_str(&key[first..=last]);
            normalized.push_str(&key[last + 1..].to_ascii_lowercase());
            normalized
        }
        _ => key.to_ascii_lowercase(),
    }
}

fn raw_config_entry(entry: &MemoryConfigEntry) -> raw::git_config_entry {
    raw::git_config_entry {
        name: entry.name.as_ptr(),
        value: entry.value.as_ptr(),
        backend_type: MEMORY_BACKEND_TYPE.as_ptr().cast::<libc::c_char>(),
        origin_path: ptr::null(),
        include_depth: 0,
        // Use a valid ConfigLevel value so ConfigEntry::level() never panics.
        level: raw::GIT_CONFIG_LEVEL_PROGRAMDATA,
    }
}

fn create_memory_backend(
    entries: Arc<Vec<MemoryConfigEntry>>,
) -> Result<Box<MemoryConfigBackend>, Error> {
    let mut backend = Box::new(MemoryConfigBackend {
        parent: unsafe { mem::zeroed() },
        entries,
    });
    unsafe {
        try_call!(raw::git_config_init_backend(
            &mut backend.parent,
            raw::GIT_CONFIG_BACKEND_VERSION
        ));
    }
    backend.parent.readonly = 1;
    backend.parent.open = Some(memory_backend_open);
    backend.parent.get = Some(memory_backend_get);
    backend.parent.set = Some(memory_backend_set);
    backend.parent.set_multivar = Some(memory_backend_set_multivar);
    backend.parent.del = Some(memory_backend_del);
    backend.parent.del_multivar = Some(memory_backend_del_multivar);
    backend.parent.iterator = Some(memory_backend_iterator);
    backend.parent.snapshot = Some(memory_backend_snapshot);
    backend.parent.lock = Some(memory_backend_lock);
    backend.parent.unlock = Some(memory_backend_unlock);
    backend.parent.free = Some(memory_backend_free);
    Ok(backend)
}

extern "C" fn memory_backend_open(
    _backend: *mut raw::git_config_backend,
    _level: raw::git_config_level_t,
    _repo: *const raw::git_repository,
) -> libc::c_int {
    0
}

extern "C" fn memory_backend_get(
    backend: *mut raw::git_config_backend,
    key: *const libc::c_char,
    out: *mut *mut raw::git_config_backend_entry,
) -> libc::c_int {
    if backend.is_null() || key.is_null() || out.is_null() {
        return raw::GIT_ERROR as libc::c_int;
    }
    unsafe {
        *out = ptr::null_mut();
        let backend = &*backend.cast::<MemoryConfigBackend>();
        let Ok(key_str) = CStr::from_ptr(key).to_str() else {
            return raw::GIT_ENOTFOUND as libc::c_int;
        };
        let normalized = normalize_config_key(key_str);
        let Some(entry) = backend
            .entries
            .iter()
            .rev()
            .find(|candidate| candidate.normalized_key == normalized)
        else {
            return raw::GIT_ENOTFOUND as libc::c_int;
        };
        let owned = Box::new(OwnedMemoryConfigBackendEntry {
            parent: raw::git_config_backend_entry {
                entry: raw_config_entry(entry),
                free: Some(memory_backend_entry_free),
            },
            _entries: Arc::clone(&backend.entries),
        });
        *out = Box::into_raw(owned).cast::<raw::git_config_backend_entry>();
        0
    }
}

extern "C" fn memory_backend_entry_free(entry: *mut raw::git_config_backend_entry) {
    if entry.is_null() {
        return;
    }
    unsafe {
        drop(Box::from_raw(entry.cast::<OwnedMemoryConfigBackendEntry>()));
    }
}

extern "C" fn memory_backend_iterator(
    out: *mut *mut raw::git_config_iterator,
    backend: *mut raw::git_config_backend,
) -> libc::c_int {
    if out.is_null() || backend.is_null() {
        return raw::GIT_ERROR as libc::c_int;
    }
    unsafe {
        *out = ptr::null_mut();
        let mem_backend = &*backend.cast::<MemoryConfigBackend>();
        let entries = Arc::clone(&mem_backend.entries);
        let raw_entries = entries
            .iter()
            .map(|entry| raw::git_config_backend_entry {
                entry: raw_config_entry(entry),
                free: None,
            })
            .collect();
        let iter = Box::new(MemoryConfigIterator {
            parent: raw::git_config_iterator {
                backend,
                flags: 0,
                next: Some(memory_iterator_next),
                free: Some(memory_iterator_free),
            },
            _entries: entries,
            raw_entries,
            index: 0,
        });
        *out = Box::into_raw(iter).cast::<raw::git_config_iterator>();
        0
    }
}

extern "C" fn memory_iterator_next(
    out: *mut *mut raw::git_config_backend_entry,
    iter: *mut raw::git_config_iterator,
) -> libc::c_int {
    if out.is_null() || iter.is_null() {
        return raw::GIT_ERROR as libc::c_int;
    }
    unsafe {
        *out = ptr::null_mut();
        let iter = &mut *iter.cast::<MemoryConfigIterator>();
        if iter.index >= iter.raw_entries.len() {
            return raw::GIT_ITEROVER as libc::c_int;
        }
        *out = &mut iter.raw_entries[iter.index];
        iter.index += 1;
        0
    }
}

extern "C" fn memory_iterator_free(iter: *mut raw::git_config_iterator) {
    if iter.is_null() {
        return;
    }
    unsafe {
        drop(Box::from_raw(iter.cast::<MemoryConfigIterator>()));
    }
}

extern "C" fn memory_backend_snapshot(
    out: *mut *mut raw::git_config_backend,
    backend: *mut raw::git_config_backend,
) -> libc::c_int {
    if out.is_null() || backend.is_null() {
        return raw::GIT_ERROR as libc::c_int;
    }
    unsafe {
        *out = ptr::null_mut();
        let src = &*backend.cast::<MemoryConfigBackend>();
        match create_memory_backend(Arc::clone(&src.entries)) {
            Ok(cloned) => {
                *out = Box::into_raw(cloned).cast::<raw::git_config_backend>();
                0
            }
            Err(_) => raw::GIT_ERROR as libc::c_int,
        }
    }
}

extern "C" fn memory_backend_set(
    _backend: *mut raw::git_config_backend,
    _name: *const libc::c_char,
    _value: *const libc::c_char,
) -> libc::c_int {
    raw::GIT_ERROR as libc::c_int
}

extern "C" fn memory_backend_set_multivar(
    _backend: *mut raw::git_config_backend,
    _name: *const libc::c_char,
    _regexp: *const libc::c_char,
    _value: *const libc::c_char,
) -> libc::c_int {
    raw::GIT_ERROR as libc::c_int
}

extern "C" fn memory_backend_del(
    _backend: *mut raw::git_config_backend,
    _name: *const libc::c_char,
) -> libc::c_int {
    raw::GIT_ERROR as libc::c_int
}

extern "C" fn memory_backend_del_multivar(
    _backend: *mut raw::git_config_backend,
    _name: *const libc::c_char,
    _regexp: *const libc::c_char,
) -> libc::c_int {
    raw::GIT_ERROR as libc::c_int
}

extern "C" fn memory_backend_lock(_backend: *mut raw::git_config_backend) -> libc::c_int {
    raw::GIT_ERROR as libc::c_int
}

extern "C" fn memory_backend_unlock(
    _backend: *mut raw::git_config_backend,
    _success: libc::c_int,
) -> libc::c_int {
    raw::GIT_ERROR as libc::c_int
}

extern "C" fn memory_backend_free(backend: *mut raw::git_config_backend) {
    if backend.is_null() {
        return;
    }
    unsafe {
        drop(Box::from_raw(backend.cast::<MemoryConfigBackend>()));
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use tempfile::TempDir;

    use crate::Config;

    #[test]
    fn smoke() {
        let _cfg = Config::new().unwrap();
        let _ = Config::find_global();
        let _ = Config::find_system();
        let _ = Config::find_xdg();
    }

    #[test]
    fn persisted() {
        let td = TempDir::new().unwrap();
        let path = td.path().join("foo");
        File::create(&path).unwrap();

        let mut cfg = Config::open(&path).unwrap();
        assert!(cfg.get_bool("foo.bar").is_err());
        cfg.set_bool("foo.k1", true).unwrap();
        cfg.set_i32("foo.k2", 1).unwrap();
        cfg.set_i64("foo.k3", 2).unwrap();
        cfg.set_str("foo.k4", "bar").unwrap();
        cfg.snapshot().unwrap();
        drop(cfg);

        let cfg = Config::open(&path).unwrap().snapshot().unwrap();
        assert_eq!(cfg.get_bool("foo.k1").unwrap(), true);
        assert_eq!(cfg.get_i32("foo.k2").unwrap(), 1);
        assert_eq!(cfg.get_i64("foo.k3").unwrap(), 2);
        assert_eq!(cfg.get_str("foo.k4").unwrap(), "bar");

        let mut entries = cfg.entries(None).unwrap();
        while let Some(entry) = entries.next() {
            let entry = entry.unwrap();
            entry.name().unwrap();
            entry.value().unwrap();
            entry.level();
        }
    }

    #[test]
    fn multivar() {
        let td = TempDir::new().unwrap();
        let path = td.path().join("foo");
        File::create(&path).unwrap();

        let mut cfg = Config::open(&path).unwrap();
        cfg.set_multivar("foo.bar", "^$", "baz").unwrap();
        cfg.set_multivar("foo.bar", "^$", "qux").unwrap();
        cfg.set_multivar("foo.bar", "^$", "quux").unwrap();
        cfg.set_multivar("foo.baz", "^$", "oki").unwrap();

        // `entries` filters by name
        let mut entries: Vec<String> = Vec::new();
        cfg.entries(Some("foo.bar"))
            .unwrap()
            .for_each(|entry| entries.push(entry.value().unwrap().to_string()))
            .unwrap();
        entries.sort();
        assert_eq!(entries, ["baz", "quux", "qux"]);

        // which is the same as `multivar` without a regex
        let mut multivals = Vec::new();
        cfg.multivar("foo.bar", None)
            .unwrap()
            .for_each(|entry| multivals.push(entry.value().unwrap().to_string()))
            .unwrap();
        multivals.sort();
        assert_eq!(multivals, entries);

        // yet _with_ a regex, `multivar` filters by value
        let mut quxish = Vec::new();
        cfg.multivar("foo.bar", Some("qu.*x"))
            .unwrap()
            .for_each(|entry| quxish.push(entry.value().unwrap().to_string()))
            .unwrap();
        quxish.sort();
        assert_eq!(quxish, ["quux", "qux"]);

        cfg.remove_multivar("foo.bar", ".*").unwrap();

        let count = |entries: super::ConfigEntries<'_>| -> usize {
            let mut c = 0;
            entries.for_each(|_| c += 1).unwrap();
            c
        };

        assert_eq!(count(cfg.entries(Some("foo.bar")).unwrap()), 0);
        assert_eq!(count(cfg.multivar("foo.bar", None).unwrap()), 0);
    }

    #[test]
    fn parse() {
        assert_eq!(Config::parse_bool("").unwrap(), false);
        assert_eq!(Config::parse_bool("false").unwrap(), false);
        assert_eq!(Config::parse_bool("no").unwrap(), false);
        assert_eq!(Config::parse_bool("off").unwrap(), false);
        assert_eq!(Config::parse_bool("0").unwrap(), false);

        assert_eq!(Config::parse_bool("true").unwrap(), true);
        assert_eq!(Config::parse_bool("yes").unwrap(), true);
        assert_eq!(Config::parse_bool("on").unwrap(), true);
        assert_eq!(Config::parse_bool("1").unwrap(), true);
        assert_eq!(Config::parse_bool("42").unwrap(), true);

        assert!(Config::parse_bool(" ").is_err());
        assert!(Config::parse_bool("some-string").is_err());
        assert!(Config::parse_bool("-").is_err());

        assert_eq!(Config::parse_i32("0").unwrap(), 0);
        assert_eq!(Config::parse_i32("1").unwrap(), 1);
        assert_eq!(Config::parse_i32("100").unwrap(), 100);
        assert_eq!(Config::parse_i32("-1").unwrap(), -1);
        assert_eq!(Config::parse_i32("-100").unwrap(), -100);
        assert_eq!(Config::parse_i32("1k").unwrap(), 1024);
        assert_eq!(Config::parse_i32("4k").unwrap(), 4096);
        assert_eq!(Config::parse_i32("1M").unwrap(), 1048576);
        assert_eq!(Config::parse_i32("1G").unwrap(), 1024 * 1024 * 1024);

        assert_eq!(Config::parse_i64("0").unwrap(), 0);
        assert_eq!(Config::parse_i64("1").unwrap(), 1);
        assert_eq!(Config::parse_i64("100").unwrap(), 100);
        assert_eq!(Config::parse_i64("-1").unwrap(), -1);
        assert_eq!(Config::parse_i64("-100").unwrap(), -100);
        assert_eq!(Config::parse_i64("1k").unwrap(), 1024);
        assert_eq!(Config::parse_i64("4k").unwrap(), 4096);
        assert_eq!(Config::parse_i64("1M").unwrap(), 1048576);
        assert_eq!(Config::parse_i64("1G").unwrap(), 1024 * 1024 * 1024);
        assert_eq!(Config::parse_i64("100G").unwrap(), 100 * 1024 * 1024 * 1024);
    }

    #[test]
    fn default_entries_lowest_precedence_and_readonly() {
        let td = TempDir::new().unwrap();
        let path = td.path().join("local-config");
        File::create(&path).unwrap();

        let mut cfg = Config::new().unwrap();
        cfg.add_file(&path, crate::ConfigLevel::Local, false)
            .unwrap();
        cfg.add_default_entries(&[
            ("CoRe.LoNgPaThS", "true"),
            ("core.autocrlf", "false"),
            ("REMOTE.MyRemote.URL", "https://example.invalid/repo.git"),
        ])
        .unwrap();

        assert!(cfg.get_bool("core.longpaths").unwrap());
        assert!(!cfg.get_bool("core.autocrlf").unwrap());
        assert_eq!(
            cfg.get_string("remote.MyRemote.url").unwrap(),
            "https://example.invalid/repo.git"
        );
        assert!(cfg.get_string("remote.myremote.url").is_err());
        match cfg.open_level(crate::ConfigLevel::App) {
            Err(err) => assert_eq!(err.code(), crate::ErrorCode::NotFound),
            Ok(_) => panic!("expected App level to stay absent"),
        }

        let snap = cfg.snapshot().unwrap();
        assert!(snap.get_bool("core.longpaths").unwrap());
        let mut seen = Vec::new();
        snap.entries(Some("core.longpaths"))
            .unwrap()
            .for_each(|entry| {
                let _ = entry.level();
                seen.push((
                    entry.name().unwrap().to_string(),
                    entry.value().unwrap().to_string(),
                ));
            })
            .unwrap();
        assert_eq!(
            seen,
            vec![("core.longpaths".to_string(), "true".to_string())]
        );

        let mut multivar_seen = Vec::new();
        cfg.multivar("core.longpaths", None)
            .unwrap()
            .for_each(|entry| {
                multivar_seen.push((
                    entry.name().unwrap().to_string(),
                    entry.value().unwrap().to_string(),
                ));
            })
            .unwrap();
        assert_eq!(
            multivar_seen,
            vec![("core.longpaths".to_string(), "true".to_string())]
        );

        let mut remote_seen = Vec::new();
        cfg.multivar("remote.MyRemote.url", None)
            .unwrap()
            .for_each(|entry| {
                remote_seen.push((
                    entry.name().unwrap().to_string(),
                    entry.value().unwrap().to_string(),
                ));
            })
            .unwrap();
        assert_eq!(
            remote_seen,
            vec![(
                "remote.MyRemote.url".to_string(),
                "https://example.invalid/repo.git".to_string()
            )]
        );

        // Writes target the writable local backend and override the in-memory default.
        cfg.set_bool("core.longpaths", false).unwrap();
        assert!(!cfg.get_bool("core.longpaths").unwrap());
        let reloaded_local = Config::open(&path).unwrap();
        assert!(!reloaded_local.get_bool("core.longpaths").unwrap());
    }
}
