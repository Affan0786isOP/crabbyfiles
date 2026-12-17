//! Windows NTFS DACL (discretionary access control list) editing
//! model for the Explorer Properties dialog.
//!
//! The model itself is platform-independent and fully testable
//! everywhere: SIDs, allow/deny ACEs, access masks, inheritance
//! flags, canonical ordering, validation, effective-rights
//! computation, and an SDDL (`D:P(A;OICI;FA;;;SY)...`) round-trip
//! for the DACL section. Only the read/apply path touches the OS,
//! and it is `cfg(windows)`-gated: on other platforms
//! [`read_dacl`]/[`apply_dacl`] return [`AclError::Unsupported`]
//! rather than pretending a change happened (the same honesty rule
//! as [`crate::permissions`] for Unix modes). Validation still runs
//! before the platform check, so an invalid DACL is reported as
//! invalid everywhere.
//!
//! Scope limits, stated plainly:
//! - DACL only. Owner/group changes and SACL (auditing) editing are
//!   not modelled; the apply path passes no owner/group/SACL, so
//!   Windows leaves them untouched.
//! - Only plain allow/deny ACEs are modelled. Object ACEs (AD
//!   extended rights), callback/conditional ACEs, and audit ACEs
//!   make [`read_dacl`] fail with [`AclError::UnsupportedAce`]
//!   instead of silently dropping them on a later rewrite.
//! - Inherited ACEs are read and displayed but never edited or
//!   written back: Windows regenerates them from the parent when
//!   inheritance is on, and writing them explicitly would freeze
//!   them. Editing happens on explicit ACEs plus the `protected`
//!   flag (inheritance disabled, `SE_DACL_PROTECTED`).
//! - A null DACL (`present == false`, everyone has full access) is
//!   distinct from an empty DACL (present, no entries, nobody has
//!   access); the model keeps them apart and validation warns
//!   about both.

use std::fmt;
use std::path::Path;

// ---------------------------------------------------------------------------
// Access mask bits (winnt.h). File and directory rights share the
// low bits; the names differ, the values do not.
// ---------------------------------------------------------------------------

pub const FILE_READ_DATA: u32 = 0x0000_0001; // dir: list directory
pub const FILE_WRITE_DATA: u32 = 0x0000_0002; // dir: add file
pub const FILE_APPEND_DATA: u32 = 0x0000_0004; // dir: add subdirectory
pub const FILE_READ_EA: u32 = 0x0000_0008;
pub const FILE_WRITE_EA: u32 = 0x0000_0010;
pub const FILE_EXECUTE: u32 = 0x0000_0020; // dir: traverse
pub const FILE_DELETE_CHILD: u32 = 0x0000_0040;
pub const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
pub const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;
/// All file/dir-specific rights.
pub const FILE_SPECIFIC_MASK: u32 = 0x0000_01ff;

pub const DELETE: u32 = 0x0001_0000;
pub const READ_CONTROL: u32 = 0x0002_0000;
pub const WRITE_DAC: u32 = 0x0004_0000;
pub const WRITE_OWNER: u32 = 0x0008_0000;
pub const SYNCHRONIZE: u32 = 0x0010_0000;
/// Standard rights valid in a DACL ACE.
pub const STANDARD_MASK: u32 = DELETE | READ_CONTROL | WRITE_DAC | WRITE_OWNER | SYNCHRONIZE;

pub const GENERIC_ALL: u32 = 0x1000_0000;
pub const GENERIC_EXECUTE: u32 = 0x2000_0000;
pub const GENERIC_WRITE: u32 = 0x4000_0000;
pub const GENERIC_READ: u32 = 0x8000_0000;
pub const GENERIC_MASK: u32 = GENERIC_ALL | GENERIC_EXECUTE | GENERIC_WRITE | GENERIC_READ;

/// Every bit a DACL ACE mask may carry. `ACCESS_SYSTEM_SECURITY`
/// (0x0100_0000, SACL access) and `MAXIMUM_ALLOWED` (0x0200_0000,
/// a request-time flag) are deliberately excluded: neither belongs
/// in a stored DACL entry.
pub const VALID_MASK: u32 = GENERIC_MASK | STANDARD_MASK | FILE_SPECIFIC_MASK;

pub const FILE_GENERIC_READ: u32 =
    READ_CONTROL | FILE_READ_DATA | FILE_READ_ATTRIBUTES | FILE_READ_EA | SYNCHRONIZE;
pub const FILE_GENERIC_WRITE: u32 = READ_CONTROL
    | FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | SYNCHRONIZE;
pub const FILE_GENERIC_EXECUTE: u32 =
    READ_CONTROL | FILE_EXECUTE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
pub const FILE_ALL_ACCESS: u32 = STANDARD_MASK | FILE_SPECIFIC_MASK;
/// Explorer's "Modify": read/write/execute plus delete.
pub const FILE_MODIFY: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE;

/// Expand generic rights to the file-specific mask Windows maps
/// them to, so presets and effective rights compare like with like.
pub fn expand_generic(mask: u32) -> u32 {
    let mut out = mask & !GENERIC_MASK;
    if mask & GENERIC_ALL != 0 {
        out |= FILE_ALL_ACCESS;
    }
    if mask & GENERIC_READ != 0 {
        out |= FILE_GENERIC_READ;
    }
    if mask & GENERIC_WRITE != 0 {
        out |= FILE_GENERIC_WRITE;
    }
    if mask & GENERIC_EXECUTE != 0 {
        out |= FILE_GENERIC_EXECUTE;
    }
    out
}

/// The basic-permission presets Explorer's Security tab offers.
/// `Custom` is any mask that is not exactly one of the presets
/// (after generic expansion).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightsPreset {
    FullControl,
    Modify,
    ReadAndExecute,
    Read,
    Write,
    Custom,
}

impl RightsPreset {
    /// Presets the UI cycles through, most permissive first.
    pub const CYCLE: [RightsPreset; 5] = [
        RightsPreset::FullControl,
        RightsPreset::Modify,
        RightsPreset::ReadAndExecute,
        RightsPreset::Read,
        RightsPreset::Write,
    ];

    pub fn mask(self) -> u32 {
        match self {
            RightsPreset::FullControl => FILE_ALL_ACCESS,
            RightsPreset::Modify => FILE_MODIFY,
            RightsPreset::ReadAndExecute => FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            RightsPreset::Read => FILE_GENERIC_READ,
            RightsPreset::Write => FILE_GENERIC_WRITE,
            RightsPreset::Custom => 0,
        }
    }

    pub fn of(mask: u32) -> RightsPreset {
        let expanded = expand_generic(mask);
        RightsPreset::CYCLE
            .into_iter()
            .find(|preset| preset.mask() == expanded)
            .unwrap_or(RightsPreset::Custom)
    }

    /// Next preset in the UI cycle; `Custom` enters at FullControl
    /// so cycling a custom mask is an explicit, visible change.
    pub fn next(self) -> RightsPreset {
        match self {
            RightsPreset::FullControl => RightsPreset::Modify,
            RightsPreset::Modify => RightsPreset::ReadAndExecute,
            RightsPreset::ReadAndExecute => RightsPreset::Read,
            RightsPreset::Read => RightsPreset::Write,
            RightsPreset::Write | RightsPreset::Custom => RightsPreset::FullControl,
        }
    }
}

// ---------------------------------------------------------------------------
// Special (specific) permissions: the individual rights behind the
// presets, as Explorer's Advanced Security dialog lists them.
// ---------------------------------------------------------------------------

/// One individually editable right. File and directory rights share
/// bit values; only the names differ (and only for the low bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpecificRight {
    pub bit: u32,
    pub file_name: &'static str,
    pub dir_name: &'static str,
}

impl SpecificRight {
    pub fn name(&self, is_dir: bool) -> &'static str {
        if is_dir {
            self.dir_name
        } else {
            self.file_name
        }
    }
}

/// Every specific + standard right a DACL ACE may carry, in
/// Explorer's Advanced Security order. Together they cover
/// `FILE_SPECIFIC_MASK | STANDARD_MASK` exactly, so any valid
/// non-generic mask is a subset of these checkboxes.
pub const SPECIFIC_RIGHTS: [SpecificRight; 14] = [
    SpecificRight {
        bit: FILE_EXECUTE,
        file_name: "Execute file",
        dir_name: "Traverse folder",
    },
    SpecificRight {
        bit: FILE_READ_DATA,
        file_name: "Read data",
        dir_name: "List folder",
    },
    SpecificRight {
        bit: FILE_READ_ATTRIBUTES,
        file_name: "Read attributes",
        dir_name: "Read attributes",
    },
    SpecificRight {
        bit: FILE_READ_EA,
        file_name: "Read extended attributes",
        dir_name: "Read extended attributes",
    },
    SpecificRight {
        bit: FILE_WRITE_DATA,
        file_name: "Write data",
        dir_name: "Create files / write data",
    },
    SpecificRight {
        bit: FILE_APPEND_DATA,
        file_name: "Append data",
        dir_name: "Create folders / append data",
    },
    SpecificRight {
        bit: FILE_WRITE_ATTRIBUTES,
        file_name: "Write attributes",
        dir_name: "Write attributes",
    },
    SpecificRight {
        bit: FILE_WRITE_EA,
        file_name: "Write extended attributes",
        dir_name: "Write extended attributes",
    },
    SpecificRight {
        bit: FILE_DELETE_CHILD,
        file_name: "Delete subfolders and files (folders)",
        dir_name: "Delete subfolders and files",
    },
    SpecificRight {
        bit: DELETE,
        file_name: "Delete",
        dir_name: "Delete",
    },
    SpecificRight {
        bit: READ_CONTROL,
        file_name: "Read permissions",
        dir_name: "Read permissions",
    },
    SpecificRight {
        bit: WRITE_DAC,
        file_name: "Change permissions",
        dir_name: "Change permissions",
    },
    SpecificRight {
        bit: WRITE_OWNER,
        file_name: "Take ownership",
        dir_name: "Take ownership",
    },
    SpecificRight {
        bit: SYNCHRONIZE,
        file_name: "Synchronize",
        dir_name: "Synchronize",
    },
];

/// How a stored mask's generic bits map to specific rights, for
/// display next to the checkboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenericMapping {
    /// Generic bits present in the stored mask (`GENERIC_*` subset).
    pub stored_generic: u32,
    /// The mask with generics expanded to specific rights: what the
    /// checkboxes show and what access checks effectively use.
    pub expanded: u32,
    /// Generic rights whose full specific mapping is contained in
    /// `expanded` (e.g. a hand-built mask covering all of
    /// `FILE_GENERIC_READ` reports `GENERIC_READ` here even when the
    /// stored mask carries no generic bit).
    pub covered_generic: u32,
}

pub fn generic_mapping(mask: u32) -> GenericMapping {
    let expanded = expand_generic(mask);
    let mut covered_generic = 0;
    for (generic, specific) in [
        (GENERIC_ALL, FILE_ALL_ACCESS),
        (GENERIC_READ, FILE_GENERIC_READ),
        (GENERIC_WRITE, FILE_GENERIC_WRITE),
        (GENERIC_EXECUTE, FILE_GENERIC_EXECUTE),
    ] {
        if expanded & specific == specific {
            covered_generic |= generic;
        }
    }
    GenericMapping {
        stored_generic: mask & GENERIC_MASK,
        expanded,
        covered_generic,
    }
}

/// Toggle one specific/standard right in a mask. Generic bits are
/// materialized first (expanded to their specific rights), so the
/// result never mixes generic and specific bits and the checkbox
/// the user flipped is exactly the bit that changes. Returns
/// `None` when `bit` is not a single specific/standard right.
pub fn toggle_specific_right(mask: u32, bit: u32) -> Option<u32> {
    if bit.count_ones() != 1 || bit & (FILE_SPECIFIC_MASK | STANDARD_MASK) == 0 {
        return None;
    }
    Some(expand_generic(mask) ^ bit)
}

// ---------------------------------------------------------------------------
// ACE inheritance flags (winnt.h).
// ---------------------------------------------------------------------------

pub const OBJECT_INHERIT: u8 = 0x01; // files inherit
pub const CONTAINER_INHERIT: u8 = 0x02; // subfolders inherit
pub const NO_PROPAGATE_INHERIT: u8 = 0x04; // only direct children
pub const INHERIT_ONLY: u8 = 0x08; // does not apply to this object
pub const INHERITED_ACE: u8 = 0x10; // came from a parent (read-only)
pub const VALID_FLAGS: u8 =
    OBJECT_INHERIT | CONTAINER_INHERIT | NO_PROPAGATE_INHERIT | INHERIT_ONLY | INHERITED_ACE;

// ---------------------------------------------------------------------------
// SID
// ---------------------------------------------------------------------------

/// A Windows security identifier in canonical string form
/// (`S-1-5-21-…-1001`). Construction validates, so a `Sid` value
/// is always well-formed; equality is string equality because the
/// stored form is canonical (no leading zeros).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sid(String);

impl Sid {
    pub fn parse(text: &str) -> Result<Sid, AclError> {
        let text = text.trim();
        let invalid = || AclError::InvalidSid(text.to_string());
        let mut parts = text.split('-');
        if parts.next() != Some("S") {
            return Err(invalid());
        }
        let mut numbers: Vec<u64> = Vec::new();
        for part in parts {
            // Canonical decimal: digits only, no leading zeros
            // (except the value 0 itself), no signs or spaces.
            if part.is_empty()
                || !part.bytes().all(|b| b.is_ascii_digit())
                || (part.len() > 1 && part.starts_with('0'))
            {
                return Err(invalid());
            }
            numbers.push(part.parse::<u64>().map_err(|_| invalid())?);
        }
        // Revision, identifier authority, then 1..=15 subauthorities
        // (SID_MAX_SUB_AUTHORITIES). Revision is 1 in practice;
        // accept any byte value Windows could emit.
        if !(3..=17).contains(&numbers.len()) || numbers[0] > 255 {
            return Err(invalid());
        }
        // Identifier authority is a 48-bit value.
        if numbers[1] > 0x0000_ffff_ffff_ffff {
            return Err(invalid());
        }
        if numbers[2..].iter().any(|n| *n > u64::from(u32::MAX)) {
            return Err(invalid());
        }
        Ok(Sid(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Binary length of the SID (8-byte header + 4 per
    /// subauthority), for ACL size estimation.
    pub fn binary_len(&self) -> usize {
        let sub_authorities = self.0.matches('-').count() - 2;
        8 + sub_authorities * 4
    }

    /// Display name for well-known SIDs, `None` for account SIDs
    /// (which need a name lookup on Windows).
    pub fn well_known_name(&self) -> Option<&'static str> {
        Some(match self.0.as_str() {
            "S-1-1-0" => "Everyone",
            "S-1-3-0" => "CREATOR OWNER",
            "S-1-3-1" => "CREATOR GROUP",
            "S-1-5-11" => "Authenticated Users",
            "S-1-5-18" => "SYSTEM",
            "S-1-5-19" => "LOCAL SERVICE",
            "S-1-5-20" => "NETWORK SERVICE",
            "S-1-5-32-544" => "Administrators",
            "S-1-5-32-545" => "Users",
            "S-1-5-32-546" => "Guests",
            _ => return None,
        })
    }

    /// Two-letter SDDL alias for the well-known SIDs above.
    fn sddl_alias(&self) -> Option<&'static str> {
        Some(match self.0.as_str() {
            "S-1-1-0" => "WD",
            "S-1-3-0" => "CO",
            "S-1-3-1" => "CG",
            "S-1-5-11" => "AU",
            "S-1-5-18" => "SY",
            "S-1-5-19" => "LS",
            "S-1-5-20" => "NS",
            "S-1-5-32-544" => "BA",
            "S-1-5-32-545" => "BU",
            "S-1-5-32-546" => "BG",
            _ => return None,
        })
    }

    fn from_sddl_alias(alias: &str) -> Option<Sid> {
        let sid = match alias {
            "WD" => "S-1-1-0",
            "CO" => "S-1-3-0",
            "CG" => "S-1-3-1",
            "AU" => "S-1-5-11",
            "SY" => "S-1-5-18",
            "LS" => "S-1-5-19",
            "NS" => "S-1-5-20",
            "BA" => "S-1-5-32-544",
            "BU" => "S-1-5-32-545",
            "BG" => "S-1-5-32-546",
            _ => return None,
        };
        Sid::parse(sid).ok()
    }

    pub fn everyone() -> Sid {
        Sid("S-1-1-0".into())
    }
    pub fn system() -> Sid {
        Sid("S-1-5-18".into())
    }
    pub fn administrators() -> Sid {
        Sid("S-1-5-32-544".into())
    }
    pub fn users() -> Sid {
        Sid("S-1-5-32-545".into())
    }
    pub fn authenticated_users() -> Sid {
        Sid("S-1-5-11".into())
    }
    pub fn creator_owner() -> Sid {
        Sid("S-1-3-0".into())
    }
}

impl fmt::Display for Sid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// ---------------------------------------------------------------------------
// ACE / DACL model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AceKind {
    Allow,
    Deny,
}

/// One DACL entry. `principal_name` is display-only (resolved on
/// Windows at read time, or the well-known name); identity is the
/// SID, so renaming an account never changes what an entry means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AceEntry {
    pub sid: Sid,
    pub principal_name: Option<String>,
    pub kind: AceKind,
    pub rights: u32,
    pub flags: u8,
}

impl AceEntry {
    pub fn new(sid: Sid, kind: AceKind, rights: u32, flags: u8) -> AceEntry {
        let principal_name = sid.well_known_name().map(str::to_string);
        AceEntry {
            sid,
            principal_name,
            kind,
            rights,
            flags,
        }
    }

    pub fn inherited(&self) -> bool {
        self.flags & INHERITED_ACE != 0
    }

    /// Inherited entries are display-only in the editor.
    pub fn editable(&self) -> bool {
        !self.inherited()
    }

    pub fn display_name(&self) -> &str {
        match &self.principal_name {
            Some(name) if !name.is_empty() => name,
            _ => self.sid.as_str(),
        }
    }

    /// Canonical-order rank: explicit deny, explicit allow,
    /// inherited deny, inherited allow (the order Windows keeps
    /// and access checks assume).
    fn canonical_rank(&self) -> u8 {
        match (self.inherited(), self.kind) {
            (false, AceKind::Deny) => 0,
            (false, AceKind::Allow) => 1,
            (true, AceKind::Deny) => 2,
            (true, AceKind::Allow) => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dacl {
    /// `false` = null DACL (no DACL at all: everyone full access).
    /// `true` with no entries = empty DACL (nobody has access).
    pub present: bool,
    /// Inheritance from the parent is disabled
    /// (`SE_DACL_PROTECTED`).
    pub protected: bool,
    /// `SE_DACL_AUTO_INHERITED`: inherited ACEs were propagated by
    /// the system rather than copied by an editor. Preserved for
    /// SDDL round-trip; the apply path does not set it (Windows
    /// manages it).
    pub auto_inherited: bool,
    pub entries: Vec<AceEntry>,
}

impl Default for Dacl {
    fn default() -> Self {
        Dacl {
            present: true,
            protected: false,
            auto_inherited: false,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSeverity {
    Error,
    Warning,
}

/// One validation finding. Errors block Apply; warnings are shown
/// but the user may proceed (lockout-shaped DACLs are sometimes
/// intentional).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclIssue {
    pub severity: IssueSeverity,
    pub code: &'static str,
    pub message: String,
    /// Entry index the finding is about, when it is about one.
    pub entry: Option<usize>,
}

impl Dacl {
    pub fn explicit_entries(&self) -> impl Iterator<Item = &AceEntry> {
        self.entries.iter().filter(|e| !e.inherited())
    }

    /// Estimated on-disk ACL size: 8-byte header plus each ACE
    /// (8-byte header + SID) padded to a 4-byte boundary. The ACL
    /// length field is 16-bit, so anything over 64 KiB cannot be
    /// stored.
    pub fn estimated_acl_bytes(&self) -> usize {
        8 + self
            .explicit_entries()
            .map(|e| (8 + e.sid.binary_len()).div_ceil(4) * 4)
            .sum::<usize>()
    }

    pub fn is_canonical(&self) -> bool {
        self.entries
            .windows(2)
            .all(|pair| pair[0].canonical_rank() <= pair[1].canonical_rank())
    }

    /// Stable-sort into canonical order. The apply path always
    /// writes canonical order; this exists so the UI can show (and
    /// tests can prove) the order that will be written.
    pub fn canonicalize(&mut self) {
        self.entries.sort_by_key(|e| e.canonical_rank());
    }

    /// Validate for editing/applying to an object that is a
    /// directory (`is_dir`) or a file. Inherited entries are
    /// checked for mask/flag sanity but not for editability rules
    /// (they are not ours to fix here).
    pub fn validate(&self, is_dir: bool) -> Vec<AclIssue> {
        let mut issues = Vec::new();
        let mut push = |severity, code, message: String, entry| {
            issues.push(AclIssue {
                severity,
                code,
                message,
                entry,
            });
        };
        if !self.present {
            push(
                IssueSeverity::Warning,
                "null-dacl",
                "No DACL: everyone has full access".into(),
                None,
            );
            if !self.entries.is_empty() {
                push(
                    IssueSeverity::Error,
                    "null-dacl-with-entries",
                    "A null DACL cannot carry entries".into(),
                    None,
                );
            }
            return issues;
        }
        if self.entries.is_empty() {
            push(
                IssueSeverity::Warning,
                "empty-dacl",
                "Empty DACL: nobody has access".into(),
                None,
            );
        }
        if self.estimated_acl_bytes() > 0xffff {
            push(
                IssueSeverity::Error,
                "acl-too-large",
                format!(
                    "DACL needs about {} bytes; the limit is 65535",
                    self.estimated_acl_bytes()
                ),
                None,
            );
        }
        if !self.is_canonical() {
            push(
                IssueSeverity::Warning,
                "non-canonical-order",
                "Entries are not in canonical order; Apply rewrites them deny-first".into(),
                None,
            );
        }
        for (i, entry) in self.entries.iter().enumerate() {
            let who = entry.display_name();
            if entry.rights == 0 {
                push(
                    IssueSeverity::Error,
                    "zero-rights",
                    format!("{who}: entry grants/denies no rights"),
                    Some(i),
                );
            }
            if entry.rights & !VALID_MASK != 0 {
                push(
                    IssueSeverity::Error,
                    "unknown-rights",
                    format!(
                        "{who}: rights {:#010x} contain bits that do not belong in a DACL",
                        entry.rights
                    ),
                    Some(i),
                );
            }
            if entry.flags & !VALID_FLAGS != 0 {
                push(
                    IssueSeverity::Error,
                    "unknown-flags",
                    format!(
                        "{who}: inheritance flags {:#04x} are not valid",
                        entry.flags
                    ),
                    Some(i),
                );
            }
            let inherits = entry.flags & (OBJECT_INHERIT | CONTAINER_INHERIT) != 0;
            if entry.flags & (NO_PROPAGATE_INHERIT | INHERIT_ONLY) != 0 && !inherits {
                push(
                    IssueSeverity::Error,
                    "inherit-modifier-without-inherit",
                    format!("{who}: no-propagate/inherit-only need an inherit flag"),
                    Some(i),
                );
            }
            // Inheritance flags on an explicit entry for a file can
            // never take effect; refuse rather than store a lie.
            // Inherited entries keep whatever the parent gave them.
            if !is_dir && entry.editable() && entry.flags & VALID_FLAGS & !INHERITED_ACE != 0 {
                push(
                    IssueSeverity::Error,
                    "inheritance-on-file",
                    format!("{who}: inheritance flags do not apply to a file"),
                    Some(i),
                );
            }
            if entry.kind == AceKind::Allow
                && entry.sid == Sid::everyone()
                && expand_generic(entry.rights) & (WRITE_DAC | WRITE_OWNER) != 0
            {
                push(
                    IssueSeverity::Warning,
                    "everyone-change-permissions",
                    "Everyone can change permissions or take ownership".into(),
                    Some(i),
                );
            }
            if entry.kind == AceKind::Deny
                && entry.sid == Sid::everyone()
                && expand_generic(entry.rights) & FILE_ALL_ACCESS == FILE_ALL_ACCESS
            {
                push(
                    IssueSeverity::Warning,
                    "deny-everyone-full",
                    "Denying Everyone full control locks out every account".into(),
                    Some(i),
                );
            }
        }
        // Duplicate explicit entries for one principal+kind+flags
        // should have been merged; overlapping allow+deny for one
        // principal is legal but worth surfacing.
        for i in 0..self.entries.len() {
            for j in (i + 1)..self.entries.len() {
                let (a, b) = (&self.entries[i], &self.entries[j]);
                if a.sid != b.sid {
                    continue;
                }
                if a.editable() && b.editable() && a.kind == b.kind && a.flags == b.flags {
                    push(
                        IssueSeverity::Warning,
                        "duplicate-entry",
                        format!(
                            "{}: duplicate explicit entries will be merged on Apply",
                            a.display_name()
                        ),
                        Some(j),
                    );
                } else if a.kind != b.kind
                    && expand_generic(a.rights) & expand_generic(b.rights) != 0
                {
                    push(
                        IssueSeverity::Warning,
                        "allow-deny-overlap",
                        format!(
                            "{}: allow and deny overlap; the deny wins for the shared rights",
                            a.display_name()
                        ),
                        Some(j),
                    );
                }
            }
        }
        if !self.entries.is_empty()
            && !self
                .entries
                .iter()
                .any(|e| e.kind == AceKind::Allow && e.flags & INHERIT_ONLY == 0)
        {
            push(
                IssueSeverity::Warning,
                "no-allow-entry",
                "No entry allows access to this object itself".into(),
                None,
            );
        }
        issues
    }

    pub fn has_errors(&self, is_dir: bool) -> bool {
        self.validate(is_dir)
            .iter()
            .any(|issue| issue.severity == IssueSeverity::Error)
    }

    /// Add an explicit entry, merging rights into an existing
    /// explicit entry for the same principal/kind/flags instead of
    /// creating a duplicate. Returns the index of the entry that
    /// now carries the rights. The DACL becomes present: adding an
    /// entry to a null DACL is how it stops being null.
    pub fn add_entry(&mut self, entry: AceEntry) -> Result<usize, AclError> {
        if entry.inherited() {
            return Err(AclError::Invalid(
                "inherited entries cannot be added; they come from the parent".into(),
            ));
        }
        self.present = true;
        if let Some(index) = self.entries.iter().position(|e| {
            e.editable() && e.sid == entry.sid && e.kind == entry.kind && e.flags == entry.flags
        }) {
            self.entries[index].rights |= entry.rights;
            return Ok(index);
        }
        // Insert at the end of its canonical rank so the list the
        // user sees stays in the order Apply will write.
        let rank = entry.canonical_rank();
        let index = self
            .entries
            .iter()
            .rposition(|e| e.canonical_rank() <= rank)
            .map(|i| i + 1)
            .unwrap_or(0);
        self.entries.insert(index, entry);
        Ok(index)
    }

    /// Remove an explicit entry. Inherited entries refuse: they
    /// are removed by disabling inheritance or editing the parent.
    pub fn remove_entry(&mut self, index: usize) -> Result<AceEntry, AclError> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| AclError::Invalid(format!("no entry at index {index}")))?;
        if entry.inherited() {
            return Err(AclError::Invalid(
                "inherited entries cannot be removed here; disable inheritance or edit the parent"
                    .into(),
            ));
        }
        Ok(self.entries.remove(index))
    }

    /// Mutate an explicit entry in place (kind/rights/flags).
    /// Re-canonicalizes afterwards because a kind flip changes the
    /// entry's rank; returns the entry's new index.
    pub fn update_entry(
        &mut self,
        index: usize,
        change: impl FnOnce(&mut AceEntry),
    ) -> Result<usize, AclError> {
        let entry = self
            .entries
            .get_mut(index)
            .ok_or_else(|| AclError::Invalid(format!("no entry at index {index}")))?;
        if entry.inherited() {
            return Err(AclError::Invalid(
                "inherited entries cannot be edited here".into(),
            ));
        }
        change(entry);
        // An edit must not smuggle in the inherited flag.
        self.entries[index].flags &= !INHERITED_ACE;
        let sid = self.entries[index].sid.clone();
        let kind = self.entries[index].kind;
        let flags = self.entries[index].flags;
        self.canonicalize();
        Ok(self
            .entries
            .iter()
            .position(|e| e.sid == sid && e.kind == kind && e.flags == flags)
            .unwrap_or(index.min(self.entries.len().saturating_sub(1))))
    }

    /// Toggle one specific right on an explicit entry (the
    /// special-permissions checkboxes). Inherited entries refuse,
    /// exactly like every other edit; generic bits in the stored
    /// mask are materialized by [`toggle_specific_right`].
    /// Returns the entry's index after re-canonicalization.
    pub fn toggle_entry_right(&mut self, index: usize, bit: u32) -> Result<usize, AclError> {
        if toggle_specific_right(0, bit).is_none() {
            return Err(AclError::Invalid(format!(
                "{bit:#010x} is not a single specific right"
            )));
        }
        self.update_entry(index, |entry| {
            entry.rights = toggle_specific_right(entry.rights, bit).expect("bit checked above");
        })
    }

    /// Effective rights for a token carrying `sids` (the user plus
    /// their groups). Inherit-only entries do not apply to the
    /// object itself. This is the documented simplification of the
    /// Windows access check for a single desired-access evaluation:
    /// granted = union of matching allows minus union of matching
    /// denies (canonical order puts denies first, so a deny always
    /// wins over an allow for the shared rights). It does not model
    /// owner-implicit READ_CONTROL/WRITE_DAC or privileges.
    pub fn effective_rights(&self, sids: &[Sid]) -> u32 {
        if !self.present {
            return FILE_ALL_ACCESS;
        }
        let (mut granted, mut denied) = (0u32, 0u32);
        for entry in &self.entries {
            if entry.flags & INHERIT_ONLY != 0 || !sids.contains(&entry.sid) {
                continue;
            }
            match entry.kind {
                AceKind::Allow => granted |= expand_generic(entry.rights),
                AceKind::Deny => denied |= expand_generic(entry.rights),
            }
        }
        granted & !denied & VALID_MASK & !GENERIC_MASK
    }

    // -----------------------------------------------------------------------
    // SDDL (DACL section only)
    // -----------------------------------------------------------------------

    pub fn to_sddl(&self) -> String {
        if !self.present {
            // SDDL spells a null DACL as "D:NO_ACCESS_CONTROL" in
            // some dialects; there is no portable spelling, so emit
            // the explicit marker our parser accepts.
            return "D:NULL".to_string();
        }
        let mut out = String::from("D:");
        if self.protected {
            out.push('P');
        }
        if self.auto_inherited {
            out.push_str("AI");
        }
        for entry in &self.entries {
            out.push('(');
            out.push(match entry.kind {
                AceKind::Allow => 'A',
                AceKind::Deny => 'D',
            });
            out.push(';');
            for (flag, code) in [
                (OBJECT_INHERIT, "OI"),
                (CONTAINER_INHERIT, "CI"),
                (NO_PROPAGATE_INHERIT, "NP"),
                (INHERIT_ONLY, "IO"),
                (INHERITED_ACE, "ID"),
            ] {
                if entry.flags & flag != 0 {
                    out.push_str(code);
                }
            }
            out.push(';');
            out.push_str(&rights_to_sddl(entry.rights));
            // Object-type / inherited-object-type GUIDs: empty for
            // plain file ACEs, then the principal.
            out.push_str(";;;");
            match entry.sid.sddl_alias() {
                Some(alias) => out.push_str(alias),
                None => out.push_str(entry.sid.as_str()),
            }
            out.push(')');
        }
        out
    }

    /// Parse an SDDL DACL section (`D:...`). Owner/group/SACL
    /// sections are rejected with an explanation rather than
    /// partially parsed.
    pub fn from_sddl(text: &str) -> Result<Dacl, AclError> {
        let text = text.trim();
        let invalid = |why: &str| AclError::InvalidSddl(format!("{why} in {text:?}"));
        let Some(rest) = text.strip_prefix("D:") else {
            return Err(invalid("only a DACL section (D:...) is supported"));
        };
        if rest == "NULL" {
            return Ok(Dacl {
                present: false,
                ..Dacl::default()
            });
        }
        let mut dacl = Dacl::default();
        let mut rest = rest;
        loop {
            if let Some(stripped) = rest.strip_prefix('P') {
                dacl.protected = true;
                rest = stripped;
            } else if let Some(stripped) = rest.strip_prefix("AI") {
                dacl.auto_inherited = true;
                rest = stripped;
            } else if let Some(stripped) = rest.strip_prefix("AR") {
                // Auto-inherit-requested: a write-time hint with no
                // stored state in this model. Refuse to drop it
                // silently.
                let _ = stripped;
                return Err(invalid("AR (auto-inherit requested) is not modelled"));
            } else {
                break;
            }
        }
        while !rest.trim().is_empty() {
            let Some(entry_text) = rest.trim_start().strip_prefix('(') else {
                return Err(invalid("expected '(' starting an entry"));
            };
            let Some(close) = entry_text.find(')') else {
                return Err(invalid("unterminated entry"));
            };
            let fields: Vec<&str> = entry_text[..close].split(';').collect();
            if fields.len() != 6 {
                return Err(invalid("an entry needs 6 ';'-separated fields"));
            }
            let kind = match fields[0] {
                "A" => AceKind::Allow,
                "D" => AceKind::Deny,
                other => return Err(invalid(&format!("entry type {other:?} is not A or D"))),
            };
            let mut flags = 0u8;
            let mut flag_text = fields[1];
            while !flag_text.is_empty() {
                if flag_text.len() < 2 {
                    return Err(invalid("truncated inheritance flag"));
                }
                let (code, tail) = flag_text.split_at(2);
                flags |= match code {
                    "OI" => OBJECT_INHERIT,
                    "CI" => CONTAINER_INHERIT,
                    "NP" => NO_PROPAGATE_INHERIT,
                    "IO" => INHERIT_ONLY,
                    "ID" => INHERITED_ACE,
                    other => return Err(invalid(&format!("unknown inheritance flag {other:?}"))),
                };
                flag_text = tail;
            }
            let rights = rights_from_sddl(fields[2]).ok_or_else(|| invalid("unknown rights"))?;
            if !fields[3].is_empty() || !fields[4].is_empty() {
                return Err(invalid("object-type GUIDs (object ACEs) are not modelled"));
            }
            let sid = match Sid::from_sddl_alias(fields[5]) {
                Some(sid) => sid,
                None => Sid::parse(fields[5])
                    .map_err(|_| invalid("principal is not a known alias or SID"))?,
            };
            dacl.entries.push(AceEntry::new(sid, kind, rights, flags));
            rest = &entry_text[close + 1..];
        }
        Ok(dacl)
    }
}

fn rights_to_sddl(rights: u32) -> String {
    match rights {
        GENERIC_ALL => "GA".into(),
        GENERIC_READ => "GR".into(),
        GENERIC_WRITE => "GW".into(),
        GENERIC_EXECUTE => "GX".into(),
        FILE_ALL_ACCESS => "FA".into(),
        FILE_GENERIC_READ => "FR".into(),
        FILE_GENERIC_WRITE => "FW".into(),
        FILE_GENERIC_EXECUTE => "FX".into(),
        _ => format!("0x{rights:08x}"),
    }
}

fn rights_from_sddl(text: &str) -> Option<u32> {
    Some(match text {
        "GA" => GENERIC_ALL,
        "GR" => GENERIC_READ,
        "GW" => GENERIC_WRITE,
        "GX" => GENERIC_EXECUTE,
        "FA" => FILE_ALL_ACCESS,
        "FR" => FILE_GENERIC_READ,
        "FW" => FILE_GENERIC_WRITE,
        "FX" => FILE_GENERIC_EXECUTE,
        "SD" => DELETE,
        "RC" => READ_CONTROL,
        "WD" => WRITE_DAC,
        "WO" => WRITE_OWNER,
        _ => {
            // SDDL also allows a hex mask, and concatenated
            // two-letter codes. Support hex plus code lists.
            if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                return u32::from_str_radix(hex, 16).ok();
            }
            if text.is_empty() || text.len() % 2 != 0 {
                return None;
            }
            let mut mask = 0u32;
            let mut rest = text;
            while !rest.is_empty() {
                let (code, tail) = rest.split_at(2);
                mask |= match code {
                    "GA" => GENERIC_ALL,
                    "GR" => GENERIC_READ,
                    "GW" => GENERIC_WRITE,
                    "GX" => GENERIC_EXECUTE,
                    "FA" => FILE_ALL_ACCESS,
                    "FR" => FILE_GENERIC_READ,
                    "FW" => FILE_GENERIC_WRITE,
                    "FX" => FILE_GENERIC_EXECUTE,
                    "SD" => DELETE,
                    "RC" => READ_CONTROL,
                    "WD" => WRITE_DAC,
                    "WO" => WRITE_OWNER,
                    _ => return None,
                };
                rest = tail;
            }
            mask
        }
    })
}

// ---------------------------------------------------------------------------
// Errors and the OS path
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum AclError {
    InvalidSid(String),
    InvalidSddl(String),
    Invalid(String),
    /// Validation errors block Apply; carries their messages.
    Validation(Vec<String>),
    /// An ACE type this model does not represent was found on disk.
    UnsupportedAce(u8),
    /// NTFS ACLs exist only on Windows.
    Unsupported,
    Io(std::io::Error),
}

impl fmt::Display for AclError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AclError::InvalidSid(sid) => write!(f, "invalid SID {sid:?}"),
            AclError::InvalidSddl(why) => write!(f, "invalid SDDL: {why}"),
            AclError::Invalid(why) => write!(f, "{why}"),
            AclError::Validation(messages) => write!(f, "{}", messages.join("; ")),
            AclError::UnsupportedAce(kind) => write!(
                f,
                "the DACL contains an entry type ({kind}) this editor does not model; \
                 refusing to rewrite it and lose entries"
            ),
            AclError::Unsupported => {
                write!(f, "NTFS ACL editing is only available on Windows")
            }
            AclError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for AclError {}

pub type AclResult<T> = Result<T, AclError>;

/// Whether the OS read/apply path exists on this platform.
pub fn acl_supported() -> bool {
    cfg!(windows)
}

/// Read the DACL of `path` (Windows only). Symlinks are not
/// followed by `GetNamedSecurityInfoW` on a reparse point the way
/// Explorer's Security tab behaves; the UI notes this for links.
pub fn read_dacl(path: &Path) -> AclResult<Dacl> {
    #[cfg(windows)]
    {
        windows::read_dacl(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(AclError::Unsupported)
    }
}

/// Resolve an account name (`DOMAIN\user`, or a bare local name)
/// to a SID (Windows only, `LookupAccountNameW`). A string that
/// already parses as a SID is returned as-is on every platform, so
/// the UI can accept pasted SIDs anywhere.
pub fn resolve_principal(name: &str) -> AclResult<Sid> {
    if let Ok(sid) = Sid::parse(name) {
        return Ok(sid);
    }
    #[cfg(windows)]
    {
        windows::resolve_principal(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        Err(AclError::Unsupported)
    }
}

/// Apply `dacl` to `path` (Windows only) and read it back.
///
/// Validation errors block the apply before anything is touched,
/// on every platform. Only explicit entries are written, in
/// canonical order with duplicates merged; inherited entries are
/// left for Windows to regenerate. A null DACL (`present ==
/// false`) is written as a null DACL, an empty present DACL as an
/// empty ACL — the two are never conflated. The returned DACL is
/// the read-back, which is the only honest "what is it now".
pub fn apply_dacl(path: &Path, dacl: &Dacl, is_dir: bool) -> AclResult<Dacl> {
    let errors: Vec<String> = dacl
        .validate(is_dir)
        .into_iter()
        .filter(|issue| issue.severity == IssueSeverity::Error)
        .map(|issue| issue.message)
        .collect();
    if !errors.is_empty() {
        return Err(AclError::Validation(errors));
    }
    #[cfg(windows)]
    {
        windows::apply_dacl(path, dacl)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(AclError::Unsupported)
    }
}

/// The explicit entries Apply would write: canonical order,
/// duplicates merged, inherited entries dropped. Pure, so the
/// write set is testable without Windows.
pub fn write_set(dacl: &Dacl) -> Vec<AceEntry> {
    let mut out: Vec<AceEntry> = Vec::new();
    for entry in dacl.explicit_entries() {
        if let Some(existing) = out.iter_mut().find(|e: &&mut AceEntry| {
            e.sid == entry.sid && e.kind == entry.kind && e.flags == entry.flags
        }) {
            existing.rights |= entry.rights;
        } else {
            out.push(entry.clone());
        }
    }
    out.sort_by_key(|e| e.canonical_rank());
    out
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    const SE_FILE_OBJECT: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    const UNPROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x2000_0000;
    const SE_DACL_PRESENT: u16 = 0x0004;
    const SE_DACL_PROTECTED: u16 = 0x1000;
    const SE_DACL_AUTO_INHERITED: u16 = 0x0400;
    const ACL_REVISION: u32 = 2;
    const ACL_SIZE_INFORMATION_CLASS: u32 = 2;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;

    #[repr(C)]
    struct AclSizeInformation {
        ace_count: u32,
        acl_bytes_in_use: u32,
        acl_bytes_free: u32,
    }

    #[repr(C)]
    struct AceHeader {
        ace_type: u8,
        ace_flags: u8,
        ace_size: u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn GetNamedSecurityInfoW(
            name: *const u16,
            object_type: u32,
            security_info: u32,
            owner: *mut *mut c_void,
            group: *mut *mut c_void,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            security_descriptor: *mut *mut c_void,
        ) -> u32;
        fn SetNamedSecurityInfoW(
            name: *mut u16,
            object_type: u32,
            security_info: u32,
            owner: *mut c_void,
            group: *mut c_void,
            dacl: *mut c_void,
            sacl: *mut c_void,
        ) -> u32;
        fn GetSecurityDescriptorControl(
            descriptor: *mut c_void,
            control: *mut u16,
            revision: *mut u32,
        ) -> i32;
        fn GetAclInformation(
            acl: *mut c_void,
            information: *mut c_void,
            length: u32,
            class: u32,
        ) -> i32;
        fn GetAce(acl: *mut c_void, index: u32, ace: *mut *mut c_void) -> i32;
        fn InitializeAcl(acl: *mut c_void, length: u32, revision: u32) -> i32;
        fn AddAccessAllowedAceEx(
            acl: *mut c_void,
            revision: u32,
            flags: u32,
            mask: u32,
            sid: *mut c_void,
        ) -> i32;
        fn AddAccessDeniedAceEx(
            acl: *mut c_void,
            revision: u32,
            flags: u32,
            mask: u32,
            sid: *mut c_void,
        ) -> i32;
        fn ConvertStringSidToSidW(text: *const u16, sid: *mut *mut c_void) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
        fn GetLengthSid(sid: *mut c_void) -> u32;
        fn LookupAccountSidW(
            system: *const u16,
            sid: *mut c_void,
            name: *mut u16,
            name_len: *mut u32,
            domain: *mut u16,
            domain_len: *mut u32,
            sid_use: *mut i32,
        ) -> i32;
        fn LookupAccountNameW(
            system: *const u16,
            account: *const u16,
            sid: *mut c_void,
            sid_len: *mut u32,
            domain: *mut u16,
            domain_len: *mut u32,
            sid_use: *mut i32,
        ) -> i32;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn wide_str(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn win_error(code: u32) -> AclError {
        AclError::Io(std::io::Error::from_raw_os_error(code as i32))
    }

    /// RAII for LocalFree allocations from the security APIs.
    struct Local(*mut c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { LocalFree(self.0) };
            }
        }
    }

    fn sid_to_string(sid: *mut c_void) -> AclResult<Sid> {
        let mut text: *mut u16 = std::ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
            return Err(AclError::Io(std::io::Error::last_os_error()));
        }
        let guard = Local(text as *mut c_void);
        let mut len = 0usize;
        while unsafe { *text.add(len) } != 0 {
            len += 1;
        }
        let units = unsafe { std::slice::from_raw_parts(text, len) };
        let string = String::from_utf16_lossy(units);
        drop(guard);
        Sid::parse(&string)
    }

    fn lookup_name(sid: *mut c_void) -> Option<String> {
        let (mut name_len, mut domain_len) = (0u32, 0u32);
        let mut sid_use = 0i32;
        unsafe {
            LookupAccountSidW(
                std::ptr::null(),
                sid,
                std::ptr::null_mut(),
                &mut name_len,
                std::ptr::null_mut(),
                &mut domain_len,
                &mut sid_use,
            );
        }
        if name_len == 0 {
            return None;
        }
        let mut name = vec![0u16; name_len as usize];
        let mut domain = vec![0u16; domain_len.max(1) as usize];
        let ok = unsafe {
            LookupAccountSidW(
                std::ptr::null(),
                sid,
                name.as_mut_ptr(),
                &mut name_len,
                domain.as_mut_ptr(),
                &mut domain_len,
                &mut sid_use,
            )
        };
        if ok == 0 {
            return None;
        }
        let trim = |buf: &[u16]| {
            String::from_utf16_lossy(buf)
                .trim_end_matches('\0')
                .to_string()
        };
        let (name, domain) = (trim(&name), trim(&domain));
        if name.is_empty() {
            None
        } else if domain.is_empty() {
            Some(name)
        } else {
            Some(format!("{domain}\\{name}"))
        }
    }

    pub fn read_dacl(path: &Path) -> AclResult<Dacl> {
        let name = wide(path);
        let mut dacl_ptr: *mut c_void = std::ptr::null_mut();
        let mut descriptor: *mut c_void = std::ptr::null_mut();
        let code = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut dacl_ptr,
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        if code != 0 {
            return Err(win_error(code));
        }
        let _descriptor_guard = Local(descriptor);
        let (mut control, mut revision) = (0u16, 0u32);
        if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == 0 {
            return Err(AclError::Io(std::io::Error::last_os_error()));
        }
        let mut dacl = Dacl {
            present: control & SE_DACL_PRESENT != 0 && !dacl_ptr.is_null(),
            protected: control & SE_DACL_PROTECTED != 0,
            auto_inherited: control & SE_DACL_AUTO_INHERITED != 0,
            entries: Vec::new(),
        };
        if !dacl.present {
            return Ok(dacl);
        }
        let mut info = AclSizeInformation {
            ace_count: 0,
            acl_bytes_in_use: 0,
            acl_bytes_free: 0,
        };
        if unsafe {
            GetAclInformation(
                dacl_ptr,
                &mut info as *mut _ as *mut c_void,
                std::mem::size_of::<AclSizeInformation>() as u32,
                ACL_SIZE_INFORMATION_CLASS,
            )
        } == 0
        {
            return Err(AclError::Io(std::io::Error::last_os_error()));
        }
        for index in 0..info.ace_count {
            let mut ace: *mut c_void = std::ptr::null_mut();
            if unsafe { GetAce(dacl_ptr, index, &mut ace) } == 0 {
                return Err(AclError::Io(std::io::Error::last_os_error()));
            }
            // ACCESS_ALLOWED_ACE / ACCESS_DENIED_ACE layout:
            // header, mask, then the SID inline.
            let header = unsafe { &*(ace as *const AceHeader) };
            let kind = match header.ace_type {
                ACCESS_ALLOWED_ACE_TYPE => AceKind::Allow,
                ACCESS_DENIED_ACE_TYPE => AceKind::Deny,
                other => return Err(AclError::UnsupportedAce(other)),
            };
            let mask = unsafe { *((ace as *const u8).add(4) as *const u32) };
            let sid_ptr = unsafe { (ace as *mut u8).add(8) as *mut c_void };
            let sid = sid_to_string(sid_ptr)?;
            let mut entry = AceEntry::new(sid, kind, mask, header.ace_flags);
            if entry.principal_name.is_none() {
                entry.principal_name = lookup_name(sid_ptr);
            }
            dacl.entries.push(entry);
        }
        Ok(dacl)
    }

    pub fn resolve_principal(name: &str) -> AclResult<Sid> {
        let account = wide_str(name.trim());
        let (mut sid_len, mut domain_len) = (0u32, 0u32);
        let mut sid_use = 0i32;
        unsafe {
            LookupAccountNameW(
                std::ptr::null(),
                account.as_ptr(),
                std::ptr::null_mut(),
                &mut sid_len,
                std::ptr::null_mut(),
                &mut domain_len,
                &mut sid_use,
            );
        }
        if sid_len == 0 {
            return Err(AclError::Io(std::io::Error::last_os_error()));
        }
        let mut sid_buf = vec![0u8; sid_len as usize];
        let mut domain = vec![0u16; domain_len.max(1) as usize];
        let ok = unsafe {
            LookupAccountNameW(
                std::ptr::null(),
                account.as_ptr(),
                sid_buf.as_mut_ptr() as *mut c_void,
                &mut sid_len,
                domain.as_mut_ptr(),
                &mut domain_len,
                &mut sid_use,
            )
        };
        if ok == 0 {
            return Err(AclError::Io(std::io::Error::last_os_error()));
        }
        sid_to_string(sid_buf.as_mut_ptr() as *mut c_void)
    }

    pub fn apply_dacl(path: &Path, dacl: &Dacl) -> AclResult<Dacl> {
        let mut name = wide(path);
        let protection = if dacl.protected {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        let info = DACL_SECURITY_INFORMATION | protection;
        if !dacl.present {
            // Null DACL: pass a null ACL pointer.
            let code = unsafe {
                SetNamedSecurityInfoW(
                    name.as_mut_ptr(),
                    SE_FILE_OBJECT,
                    info,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if code != 0 {
                return Err(win_error(code));
            }
            return read_dacl(path);
        }
        let entries = write_set(dacl);
        // Convert SIDs first so the ACL buffer can be sized from
        // the real binary lengths.
        let mut sids: Vec<Local> = Vec::new();
        let mut acl_bytes = 8usize;
        for entry in &entries {
            let text = wide_str(entry.sid.as_str());
            let mut sid: *mut c_void = std::ptr::null_mut();
            if unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut sid) } == 0 {
                return Err(AclError::Io(std::io::Error::last_os_error()));
            }
            acl_bytes += (8 + unsafe { GetLengthSid(sid) } as usize).div_ceil(4) * 4;
            sids.push(Local(sid));
        }
        // 4-byte-aligned ACL buffer.
        let mut acl_buf = vec![0u32; acl_bytes.div_ceil(4)];
        let acl_ptr = acl_buf.as_mut_ptr() as *mut c_void;
        if unsafe { InitializeAcl(acl_ptr, acl_bytes as u32, ACL_REVISION) } == 0 {
            return Err(AclError::Io(std::io::Error::last_os_error()));
        }
        for (entry, sid) in entries.iter().zip(sids.iter()) {
            let flags = u32::from(entry.flags & !INHERITED_ACE);
            let ok = unsafe {
                match entry.kind {
                    AceKind::Allow => {
                        AddAccessAllowedAceEx(acl_ptr, ACL_REVISION, flags, entry.rights, sid.0)
                    }
                    AceKind::Deny => {
                        AddAccessDeniedAceEx(acl_ptr, ACL_REVISION, flags, entry.rights, sid.0)
                    }
                }
            };
            if ok == 0 {
                return Err(AclError::Io(std::io::Error::last_os_error()));
            }
        }
        let code = unsafe {
            SetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                info,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                acl_ptr,
                std::ptr::null_mut(),
            )
        };
        if code != 0 {
            return Err(win_error(code));
        }
        read_dacl(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sid: Sid, kind: AceKind, rights: u32, flags: u8) -> AceEntry {
        AceEntry::new(sid, kind, rights, flags)
    }

    #[test]
    fn sid_parsing_canonical() {
        assert_eq!(Sid::parse("S-1-5-18").unwrap(), Sid::system());
        assert_eq!(
            Sid::parse(" S-1-5-21-1004336348-1177238915-682003330-512 ")
                .unwrap()
                .as_str(),
            "S-1-5-21-1004336348-1177238915-682003330-512"
        );
        assert_eq!(Sid::system().binary_len(), 12);
        assert_eq!(Sid::parse("S-1-5-21-1-2-3-1001").unwrap().binary_len(), 28);
        for bad in [
            "",
            "S-1-5",
            "s-1-5-18",
            "S-1-5-018",
            "S-1-5--18",
            "S-1-5-18-",
            "S-256-5-18",
            "S-1-281474976710656-18", // authority over 48 bits
            "S-1-5-4294967296",       // subauthority over u32
            "S-1-5-18x",
            "Administrators",
            // 16 subauthorities: one over the maximum.
            "S-1-5-1-2-3-4-5-6-7-8-9-10-11-12-13-14-15-16",
        ] {
            assert!(Sid::parse(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn generic_expansion_and_presets() {
        assert_eq!(expand_generic(GENERIC_ALL), FILE_ALL_ACCESS);
        assert_eq!(expand_generic(GENERIC_READ), 0x0012_0089);
        assert_eq!(expand_generic(GENERIC_WRITE), 0x0012_0116);
        assert_eq!(expand_generic(GENERIC_EXECUTE), 0x0012_00a0);
        assert_eq!(RightsPreset::Modify.mask(), 0x0013_01bf);
        assert_eq!(RightsPreset::of(GENERIC_ALL), RightsPreset::FullControl);
        assert_eq!(RightsPreset::of(FILE_ALL_ACCESS), RightsPreset::FullControl);
        assert_eq!(
            RightsPreset::of(FILE_GENERIC_READ | FILE_GENERIC_EXECUTE),
            RightsPreset::ReadAndExecute
        );
        assert_eq!(RightsPreset::of(FILE_READ_DATA), RightsPreset::Custom);
        assert_eq!(RightsPreset::Write.next(), RightsPreset::FullControl);
        assert_eq!(RightsPreset::Custom.next(), RightsPreset::FullControl);
    }

    #[test]
    fn sddl_round_trip() {
        let mut dacl = Dacl {
            present: true,
            protected: true,
            auto_inherited: false,
            entries: vec![
                entry(Sid::everyone(), AceKind::Deny, FILE_GENERIC_WRITE, 0),
                entry(
                    Sid::administrators(),
                    AceKind::Allow,
                    FILE_ALL_ACCESS,
                    OBJECT_INHERIT | CONTAINER_INHERIT,
                ),
                entry(
                    Sid::parse("S-1-5-21-1-2-3-1001").unwrap(),
                    AceKind::Allow,
                    RightsPreset::Modify.mask(),
                    OBJECT_INHERIT | CONTAINER_INHERIT | NO_PROPAGATE_INHERIT,
                ),
                entry(
                    Sid::users(),
                    AceKind::Allow,
                    FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                    INHERITED_ACE | OBJECT_INHERIT | CONTAINER_INHERIT,
                ),
            ],
        };
        let sddl = dacl.to_sddl();
        assert_eq!(
            sddl,
            "D:P(D;;FW;;;WD)(A;OICI;FA;;;BA)\
             (A;OICINP;0x001301bf;;;S-1-5-21-1-2-3-1001)(A;OICIID;0x001200a9;;;BU)"
        );
        let parsed = Dacl::from_sddl(&sddl).unwrap();
        // Names are display-only and re-derived for well-known
        // SIDs; the account SID has none either way.
        assert_eq!(parsed, dacl);
        // Auto-inherited flag and generic rights codes.
        dacl.auto_inherited = true;
        dacl.entries[0].rights = GENERIC_ALL;
        let parsed = Dacl::from_sddl(&dacl.to_sddl()).unwrap();
        assert_eq!(parsed, dacl);
        // Null vs empty stay distinct through SDDL.
        let null = Dacl {
            present: false,
            ..Dacl::default()
        };
        assert_eq!(Dacl::from_sddl(&null.to_sddl()).unwrap(), null);
        assert_eq!(Dacl::default().to_sddl(), "D:");
        assert_eq!(Dacl::from_sddl("D:").unwrap(), Dacl::default());
        // Concatenated codes and hex masks parse.
        let parsed = Dacl::from_sddl("D:(A;;FRFX;;;BU)(D;;0x00000002;;;WD)").unwrap();
        assert_eq!(
            parsed.entries[0].rights,
            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE
        );
        assert_eq!(parsed.entries[1].rights, FILE_WRITE_DATA);
    }

    #[test]
    fn sddl_rejects_unmodelled_sections() {
        for bad in [
            "O:SYD:(A;;FA;;;SY)",   // owner section
            "D:AR(A;;FA;;;SY)",     // auto-inherit requested
            "D:(AU;SA;FA;;;WD)",    // audit ACE
            "D:(A;;FA;{guid};;SY)", // object ACE
            "D:(A;ZZ;FA;;;SY)",     // unknown flag
            "D:(A;;ZZ;;;SY)",       // unknown rights
            "D:(A;;FA;;;XX)",       // unknown principal
            "D:(A;;FA;;;SY",        // unterminated
            "D:(A;FA;;;SY)",        // wrong field count
            "",
        ] {
            assert!(Dacl::from_sddl(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn validation_errors_and_warnings() {
        // Clean folder DACL: no findings.
        let clean = Dacl::from_sddl("D:(A;OICI;FA;;;BA)(A;OICI;FR;;;BU)").unwrap();
        assert!(clean.validate(true).is_empty());
        // Same entries on a file: inheritance flags are errors.
        let issues = clean.validate(false);
        assert_eq!(issues.len(), 2);
        assert!(issues
            .iter()
            .all(|i| i.severity == IssueSeverity::Error && i.code == "inheritance-on-file"));
        // Zero/unknown rights and unknown flags.
        let bad = Dacl {
            entries: vec![
                entry(Sid::users(), AceKind::Allow, 0, 0),
                entry(Sid::users(), AceKind::Allow, 0x0100_0000, 0x80),
                entry(Sid::users(), AceKind::Allow, FILE_READ_DATA, INHERIT_ONLY),
            ],
            ..Dacl::default()
        };
        let codes: Vec<&str> = bad.validate(true).iter().map(|i| i.code).collect();
        assert!(codes.contains(&"zero-rights"), "{codes:?}");
        assert!(codes.contains(&"unknown-rights"), "{codes:?}");
        assert!(codes.contains(&"unknown-flags"), "{codes:?}");
        assert!(
            codes.contains(&"inherit-modifier-without-inherit"),
            "{codes:?}"
        );
        assert!(bad.has_errors(true));
        // Lockout shapes warn, never error.
        let lockout = Dacl::from_sddl("D:(D;;FA;;;WD)").unwrap();
        let issues = lockout.validate(true);
        assert!(issues.iter().all(|i| i.severity == IssueSeverity::Warning));
        assert!(issues.iter().any(|i| i.code == "deny-everyone-full"));
        assert!(issues.iter().any(|i| i.code == "no-allow-entry"));
        assert!(!lockout.has_errors(true));
        // Null and empty DACLs warn distinctly.
        let null = Dacl {
            present: false,
            ..Dacl::default()
        };
        assert_eq!(null.validate(true)[0].code, "null-dacl");
        assert_eq!(Dacl::default().validate(true)[0].code, "empty-dacl");
        // Duplicate + overlap warnings.
        let dup = Dacl::from_sddl("D:(A;;FR;;;BU)(A;;FW;;;BU)(D;;FR;;;BU)").unwrap();
        let codes: Vec<&str> = dup.validate(true).iter().map(|i| i.code).collect();
        assert!(codes.contains(&"duplicate-entry"), "{codes:?}");
        assert!(codes.contains(&"allow-deny-overlap"), "{codes:?}");
        assert!(codes.contains(&"non-canonical-order"), "{codes:?}");
    }

    #[test]
    fn editing_rules_inherited_and_merge() {
        let mut dacl = Dacl::from_sddl("D:(A;OICIID;FR;;;BU)").unwrap();
        // Inherited entry refuses edit/remove.
        assert!(dacl.remove_entry(0).is_err());
        assert!(dacl
            .update_entry(0, |e| e.rights = FILE_ALL_ACCESS)
            .is_err());
        assert!(dacl
            .add_entry(entry(
                Sid::users(),
                AceKind::Allow,
                FILE_READ_DATA,
                INHERITED_ACE
            ))
            .is_err());
        // Adding an explicit deny inserts before the inherited allow.
        let index = dacl
            .add_entry(entry(Sid::everyone(), AceKind::Deny, FILE_WRITE_DATA, 0))
            .unwrap();
        assert_eq!(index, 0);
        assert!(dacl.is_canonical());
        // Adding the same principal/kind/flags merges rights.
        let index = dacl
            .add_entry(entry(Sid::everyone(), AceKind::Deny, FILE_APPEND_DATA, 0))
            .unwrap();
        assert_eq!(index, 0);
        assert_eq!(dacl.entries.len(), 2);
        assert_eq!(dacl.entries[0].rights, FILE_WRITE_DATA | FILE_APPEND_DATA);
        // Flipping kind re-canonicalizes and reports the new index.
        let index = dacl.update_entry(0, |e| e.kind = AceKind::Allow).unwrap();
        assert_eq!(index, 0, "explicit allow still precedes inherited");
        assert!(dacl.is_canonical());
        // Removing works for explicit entries.
        assert_eq!(dacl.remove_entry(0).unwrap().sid, Sid::everyone());
        assert_eq!(dacl.entries.len(), 1);
        assert!(dacl.remove_entry(9).is_err());
    }

    #[test]
    fn effective_rights_deny_wins() {
        let dacl =
            Dacl::from_sddl("D:P(D;;FW;;;WD)(A;OICI;FA;;;BA)(A;;FR;;;BU)(A;IO;FA;;;AU)").unwrap();
        // A user in Users+Everyone: the Everyone deny of the
        // write set also strips the READ_CONTROL/SYNCHRONIZE bits
        // shared with the read set, leaving the read-specific bits.
        let rights = dacl.effective_rights(&[Sid::users(), Sid::everyone()]);
        assert_eq!(rights, FILE_READ_DATA | FILE_READ_EA | FILE_READ_ATTRIBUTES);
        // Administrator (also in Everyone): full minus write set.
        let rights = dacl.effective_rights(&[Sid::administrators(), Sid::everyone()]);
        assert_eq!(rights, FILE_ALL_ACCESS & !FILE_GENERIC_WRITE);
        // Inherit-only entry does not apply to the object itself.
        assert_eq!(dacl.effective_rights(&[Sid::authenticated_users()]), 0);
        // Null DACL grants everything; empty grants nothing.
        let null = Dacl {
            present: false,
            ..Dacl::default()
        };
        assert_eq!(null.effective_rights(&[]), FILE_ALL_ACCESS);
        assert_eq!(Dacl::default().effective_rights(&[Sid::users()]), 0);
    }

    #[test]
    fn write_set_merges_and_drops_inherited() {
        let dacl =
            Dacl::from_sddl("D:(A;;FR;;;BU)(A;OICIID;FA;;;BA)(D;;FW;;;WD)(A;;FX;;;BU)").unwrap();
        let set = write_set(&dacl);
        assert_eq!(set.len(), 2);
        assert_eq!(set[0].kind, AceKind::Deny, "canonical: deny first");
        assert_eq!(set[1].sid, Sid::users());
        assert_eq!(
            set[1].rights,
            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            "duplicate explicit entries merged"
        );
        assert!(set.iter().all(|e| !e.inherited()));
    }

    #[test]
    fn apply_validates_before_platform_check() {
        let dir = std::env::temp_dir();
        // Invalid DACL: validation error on every platform, and
        // nothing is touched.
        let bad = Dacl {
            entries: vec![entry(Sid::users(), AceKind::Allow, 0, 0)],
            ..Dacl::default()
        };
        assert!(matches!(
            apply_dacl(&dir, &bad, true),
            Err(AclError::Validation(_))
        ));
        #[cfg(not(windows))]
        {
            // Valid DACL on a non-Windows platform: honest
            // Unsupported, never a fake success.
            let good = Dacl::from_sddl("D:(A;OICI;FA;;;BA)").unwrap();
            assert!(matches!(
                apply_dacl(&dir, &good, true),
                Err(AclError::Unsupported)
            ));
            assert!(matches!(read_dacl(&dir), Err(AclError::Unsupported)));
            assert!(!acl_supported());
            // SID strings resolve anywhere; account names do not.
            assert_eq!(resolve_principal("S-1-5-18").unwrap(), Sid::system());
            assert!(matches!(
                resolve_principal("DOMAIN\\user"),
                Err(AclError::Unsupported)
            ));
        }
    }

    #[test]
    fn specific_rights_cover_every_editable_bit() {
        let mut union = 0u32;
        for right in SPECIFIC_RIGHTS {
            assert_eq!(right.bit.count_ones(), 1, "one bit per checkbox");
            assert_eq!(union & right.bit, 0, "no duplicate checkbox bits");
            union |= right.bit;
            assert!(!right.name(true).is_empty() && !right.name(false).is_empty());
        }
        assert_eq!(union, FILE_SPECIFIC_MASK | STANDARD_MASK);
        // File vs directory naming differs where the meaning does.
        let by_bit = |bit| SPECIFIC_RIGHTS.iter().find(|r| r.bit == bit).unwrap();
        assert_eq!(by_bit(FILE_READ_DATA).name(true), "List folder");
        assert_eq!(by_bit(FILE_READ_DATA).name(false), "Read data");
        assert_eq!(by_bit(FILE_EXECUTE).name(true), "Traverse folder");
        assert_eq!(by_bit(FILE_EXECUTE).name(false), "Execute file");
        assert_eq!(by_bit(WRITE_DAC).name(true), by_bit(WRITE_DAC).name(false));
    }

    #[test]
    fn toggle_specific_right_materializes_generics() {
        // Flipping a checkbox on a generic mask expands the generic
        // bits first: exactly that one specific bit changes.
        assert_eq!(
            toggle_specific_right(GENERIC_READ, FILE_READ_DATA),
            Some(FILE_GENERIC_READ & !FILE_READ_DATA)
        );
        assert_eq!(
            toggle_specific_right(GENERIC_ALL | GENERIC_READ, WRITE_OWNER),
            Some(FILE_ALL_ACCESS & !WRITE_OWNER)
        );
        // Toggling twice restores the expanded mask.
        let once = toggle_specific_right(FILE_GENERIC_READ, DELETE).unwrap();
        assert_eq!(toggle_specific_right(once, DELETE), Some(FILE_GENERIC_READ));
        // Non-specific bits are not checkboxes.
        for bad in [
            0,
            GENERIC_READ,
            FILE_READ_DATA | FILE_WRITE_DATA,
            0x0100_0000,
        ] {
            assert_eq!(
                toggle_specific_right(FILE_ALL_ACCESS, bad),
                None,
                "{bad:#x}"
            );
        }
    }

    #[test]
    fn generic_mapping_display_facts() {
        let stored = generic_mapping(GENERIC_READ | DELETE);
        assert_eq!(stored.stored_generic, GENERIC_READ);
        assert_eq!(stored.expanded, FILE_GENERIC_READ | DELETE);
        assert_eq!(stored.covered_generic, GENERIC_READ);
        // Hand-built specific mask covering generic write reports the
        // coverage even with no stored generic bit.
        let built = generic_mapping(FILE_GENERIC_WRITE | FILE_EXECUTE);
        assert_eq!(built.stored_generic, 0);
        assert_eq!(built.covered_generic, GENERIC_WRITE);
        assert_eq!(
            generic_mapping(FILE_ALL_ACCESS).covered_generic,
            GENERIC_MASK
        );
        assert_eq!(generic_mapping(FILE_READ_DATA).covered_generic, 0);
        assert_eq!(generic_mapping(0).expanded, 0);
    }

    #[test]
    fn custom_masks_round_trip_sddl_and_canonical_order() {
        // Every single checkbox bit, plus arbitrary custom mixes
        // (generic+specific, standard-only, near-full), survive an
        // SDDL round-trip byte-for-byte in mask value.
        let mut masks: Vec<u32> = SPECIFIC_RIGHTS.iter().map(|r| r.bit).collect();
        masks.extend([
            FILE_READ_DATA | FILE_EXECUTE | WRITE_DAC,
            GENERIC_READ | DELETE,
            GENERIC_ALL | FILE_READ_DATA,
            FILE_ALL_ACCESS & !SYNCHRONIZE,
            READ_CONTROL | SYNCHRONIZE,
            0x0013_01bf, // Modify, as stored by Explorer
        ]);
        for mask in masks {
            let dacl = Dacl {
                entries: vec![
                    entry(Sid::users(), AceKind::Deny, mask, 0),
                    entry(Sid::administrators(), AceKind::Allow, mask, OBJECT_INHERIT),
                ],
                ..Dacl::default()
            };
            let parsed = Dacl::from_sddl(&dacl.to_sddl()).unwrap();
            assert_eq!(parsed, dacl, "mask {mask:#010x} via {}", dacl.to_sddl());
            assert!(parsed.is_canonical());
        }
        // Toggling a custom mask keeps canonical order (deny first)
        // and the entry stays selected at its index.
        let mut dacl = Dacl::from_sddl("D:(A;;FR;;;BA)(D;;0x00000021;;;BU)").unwrap();
        assert!(!dacl.is_canonical());
        let index = dacl.toggle_entry_right(1, WRITE_DAC).unwrap();
        assert_eq!(index, 0, "deny re-canonicalized to the front");
        assert!(dacl.is_canonical());
        assert_eq!(dacl.entries[0].rights, 0x0004_0021);
        assert_eq!(Dacl::from_sddl(&dacl.to_sddl()).unwrap(), dacl);
    }

    #[test]
    fn toggle_entry_right_refuses_inherited_and_bad_bits() {
        let mut dacl = Dacl::from_sddl("D:(A;OICI;FA;;;BA)(A;OICIID;FR;;;BU)").unwrap();
        let before = dacl.clone();
        assert!(dacl.toggle_entry_right(1, DELETE).is_err(), "inherited");
        assert!(
            dacl.toggle_entry_right(0, GENERIC_READ).is_err(),
            "generic bit"
        );
        assert!(dacl.toggle_entry_right(9, DELETE).is_err(), "no such entry");
        assert_eq!(dacl, before, "refused toggles change nothing");
        // Unchecking every right is the existing zero-rights error,
        // so Apply stays blocked rather than storing a no-op ACE.
        let mut single = Dacl::from_sddl("D:(A;;0x00000001;;;BU)").unwrap();
        single.toggle_entry_right(0, FILE_READ_DATA).unwrap();
        assert_eq!(single.entries[0].rights, 0);
        assert!(single.has_errors(true));
    }

    #[test]
    fn everyone_change_permissions_warns() {
        let dacl = Dacl::from_sddl("D:(A;;0x00040000;;;WD)").unwrap();
        let issues = dacl.validate(true);
        assert!(issues.iter().any(
            |i| i.code == "everyone-change-permissions" && i.severity == IssueSeverity::Warning
        ));
        assert!(!dacl.has_errors(true), "warning only, user may proceed");
        // The same right for Administrators is ordinary Full control.
        let admins = Dacl::from_sddl("D:(A;;FA;;;BA)").unwrap();
        assert!(!admins
            .validate(true)
            .iter()
            .any(|i| i.code == "everyone-change-permissions"));
    }
}
