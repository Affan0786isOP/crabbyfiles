/* Link layout for the ring-3 init programs: RX text (headers
 * included, so AT_PHDR is valid) at 0x400000, RW data/BSS at
 * 0x401000. Two PT_LOADs, W^X clean, page-separated — exactly the
 * subset the kernel ELF loader accepts. */
ENTRY(_start)
PHDRS
{
    text PT_LOAD FILEHDR PHDRS FLAGS(5); /* R+X, headers included */
    data PT_LOAD FLAGS(6); /* R+W */
}
SECTIONS
{
    . = 0x400000 + SIZEOF_HEADERS;
    .text : { *(.text) } :text
    . = 0x401000;
    .data : { *(.data) } :data
    .bss  : { *(.bss) }  :data
    /DISCARD/ : { *(.comment) *(.note*) *(.eh_frame*) }
}
