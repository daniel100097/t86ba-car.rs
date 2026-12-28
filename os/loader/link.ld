ENTRY(_start)
SECTIONS
{
	. = BASE;
	.text : { *start.o(.text*) *(.text* .rodata* .data*) }
	. = ALIGN(4);
	__bss_start = .;
	.bss : { *(.bss* COMMON) }
	. = ALIGN(4);
	__bss_end = .;
	/DISCARD/ : { *(.comment .note* .ARM.*) }
}
