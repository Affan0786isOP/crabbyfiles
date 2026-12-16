/* Crabby userspace init program (ring 3, int 0x80 ABI).
 *
 * One source, two processes: build-user-elfs.sh assembles it with
 * --defsym CHAR=65/66 ('A'/'B') and EXIT_CODE=11/22. Both load at
 * the same virtual addresses in separate address spaces; the only
 * difference in the images is the identity byte and exit code, so
 * interleaved A/B output with correct per-process counters proves
 * isolation + preemption, not cooperation: the main loop never
 * yields, it busy-waits and writes one character per iteration.
 * The timer IRQ is the only way the other process gets the CPU.
 *
 * Syscalls (docs/USERSPACE.md): rax=number, rdi/rsi/rdx=args,
 * result in rax, all other registers preserved.
 *   0 exit(code)  1 write(fd,buf,len)  2 yield  3 getpid
 *   4 uptime      5 brk(new_break)
 */
    .text
    .globl _start
_start:
    /* argc must be 1 (initial-stack contract). */
    cmpq $1, (%rsp)
    jne .Lfail99

    /* getpid -> patch the digit into the hello string. */
    mov $3, %rax
    int $0x80
    add $'0', %rax
    mov %al, pid_digit(%rip)

    lea hello(%rip), %rsi
    mov $hello_len, %rdx
    call write_stdout

    /* write(1, 0x1000, 4): kernel/low pointer must be -EFAULT. */
    mov $1, %rax
    mov $1, %rdi
    mov $0x1000, %rsi
    mov $4, %rdx
    int $0x80
    cmp $-14, %rax
    jne .Lfail90
    lea efault_msg(%rip), %rsi
    mov $efault_len, %rdx
    call write_stdout

    /* Unknown syscall must be -ENOSYS. */
    mov $999, %rax
    int $0x80
    cmp $-38, %rax
    jne .Lfail91

    /* brk: query, grow 8 KiB, touch the far end, verify. */
    mov $5, %rax
    xor %rdi, %rdi
    int $0x80
    mov %rax, %r12          /* old break */
    lea 0x2000(%rax), %rdi
    mov $5, %rax
    int $0x80
    lea 0x2000(%r12), %rcx
    cmp %rcx, %rax
    jne .Lfail92
    movb $0x5A, 0x1FF0(%r12)
    cmpb $0x5A, 0x1FF0(%r12)
    jne .Lfail92

    /* Main loop: 40 iterations, busy-wait + one char, no yield.
     * The wait is paced by the uptime syscall (spin until the
     * timer advances one tick) rather than a fixed instruction
     * count, so preemption is exercised deterministically at any
     * emulator/host speed: a 2-tick quantum expires mid-loop no
     * matter how fast the busy loop itself runs. */
    xor %rbx, %rbx          /* i */
.Lloop:
    mov $4, %rax            /* uptime */
    int $0x80
    mov %rax, %r13          /* start tick */
.Ldelay:
    mov $10000, %rcx
.Lspin:
    dec %rcx
    jnz .Lspin
    mov $4, %rax
    int $0x80
    cmp %r13, %rax
    je .Ldelay
    lea char_byte(%rip), %rsi
    mov $1, %rdx
    call write_stdout
    incq counter(%rip)
    inc %rbx
    cmp $40, %rbx
    jb .Lloop

    /* counter must be exactly 40 in *this* address space. */
    cmpq $40, counter(%rip)
    jne .Lfail93
    lea done_msg(%rip), %rsi
    mov $done_len, %rdx
    call write_stdout

    mov $EXIT_CODE, %rdi
    mov $0, %rax
    int $0x80
.Lhang:
    jmp .Lhang

/* write(1, rsi, rdx); preserves rbx/r12 (kernel preserves all but rax). */
write_stdout:
    mov $1, %rax
    mov $1, %rdi
    int $0x80
    ret

.Lfail90:
    mov $90, %rdi
    jmp .Lexit
.Lfail91:
    mov $91, %rdi
    jmp .Lexit
.Lfail92:
    mov $92, %rdi
    jmp .Lexit
.Lfail93:
    mov $93, %rdi
    jmp .Lexit
.Lfail99:
    mov $99, %rdi
.Lexit:
    mov $0, %rax
    int $0x80
    jmp .Lhang

    .data
char_byte:
    .byte CHAR
hello:
    .ascii "user "
    .byte CHAR
    .ascii ": hello pid="
pid_digit:
    .ascii "?"
    .ascii "\n"
    .equ hello_len, . - hello
efault_msg:
    .ascii "user "
    .byte CHAR
    .ascii ": bad-ptr EFAULT + ENOSYS + brk ok\n"
    .equ efault_len, . - efault_msg
done_msg:
    .ascii "\nuser "
    .byte CHAR
    .ascii ": done counter=40\n"
    .equ done_len, . - done_msg

    .bss
counter:
    .quad 0

    .section .note.GNU-stack,"",@progbits
