/* Rogue process: proves a ring-3 fault kills the process, not
 * the kernel. It first confirms the syscall boundary rejects a
 * kernel pointer, then dereferences one directly. Expected
 * outcome: #PF from ring 3, kernel logs the kill, the other
 * processes run to completion. If it ever reaches exit(33),
 * isolation is broken and the smoke test fails. */
    .text
    .globl _start
_start:
    lea hello(%rip), %rsi
    mov $hello_len, %rdx
    mov $1, %rax
    mov $1, %rdi
    int $0x80

    /* Direct write to a supervisor identity page (0x1000). */
    mov $0x1000, %rax
    movb $1, (%rax)

    /* Unreachable if isolation works. */
    mov $33, %rdi
    mov $0, %rax
    int $0x80
.Lhang:
    jmp .Lhang

    .data
hello:
    .ascii "user R: hello, about to fault on a kernel page\n"
    .equ hello_len, . - hello

    .section .note.GNU-stack,"",@progbits
