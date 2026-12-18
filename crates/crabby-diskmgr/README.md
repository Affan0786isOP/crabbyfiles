# Crabby Disk Management

Disks, partitions and mounted volumes from `/proc/partitions`,
`/proc/mounts`, `/sys/block`, `/dev/disk/by-*` labels/UUIDs and
`statvfs` usage; Windows drive-letter volumes and macOS `diskutil`
models in `winmac` (parser-tested, real-hardware proof owed).

Bundle additions: read-only GPT/MBR/hybrid partition-table parser
with header/entry CRC32 verification and type-GUID names
(`--table <device-or-image>`, never writes), `/etc/fstab` model
(`--fstab`), persisted theme/locale/selected-disk preferences,
En/Fr/De/Es label model (not yet wired into GUI chrome), agent `diskmgr.health` / `diskmgr.fstab` verbs.

Safety: format/create/delete/resize are described, risk-labelled and
typed-confirmation-gated but DISABLED — they never execute, including
via the agent API. Mount/unmount go through `udisksctl` (polkit
decides) and refuse system mounts.

Health/layout depth (`src/health.rs`): pure parsers for NVMe
SMART/Health log pages and ATA SMART attribute/threshold tables
with counter-driven assessments, GPT primary-vs-backup assessment
(512- and 4096-byte sectors, hybrid-MBR flag, plan-only recovery
verdict, never writes), and free-gap/1 MiB-alignment analysis.

Limits: no privileged SMART/NVMe ioctl is issued, so assessments
cover caller-supplied log bytes only, not a live drive verdict; no
LVM/RAID/ZFS pool model; GPT probe assumes 512-byte sectors unless
caller supplies otherwise; i18n label model only (GUI wiring owed);
screen-reader proof owed.
