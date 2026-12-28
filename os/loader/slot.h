/* Flash layout shared by the loader, the image builder and the updater. */
#ifndef SLOT_H
#define SLOT_H

#define SLOT_MAGIC	0x53524143	/* "CARS" */
#define SLOT_A		0x060000
#define SLOT_B		0x7b0000
#define SLOT_SIZE	0x750000
#define SLOT_KERNEL	0x001000	/* offsets inside a slot */
#define SLOT_ROOTFS	0x300000

struct slot {
	uint32_t magic;
	uint32_t sequence;	/* the higher one wins */
	uint32_t kernel_len, kernel_crc;
	uint32_t dtb_off, dtb_len, dtb_crc;
	uint32_t rootfs_len, rootfs_crc;
	char version[24];
	uint32_t header_crc;	/* over everything above */
	uint32_t confirmed;	/* erased until this slot has been healthy once, then 0 */
};

/* RTC general purpose registers keep their value across a reset, not power loss. */
#define RTC_FEL_FLAG	0x07000108	/* checked by boot0 */
#define RTC_FEL_MAGIC	0x5aa5a55a
#define RTC_TRIES	0x07000114	/* TRIES_MAGIC | fallback | slot << 8 | attempts */
#define TRIES_MAGIC	0xcb000000	/* Linux clears the word once it is healthy */
#define TRIES_FALLBACK	0x200
#define TRIES_MAX	3
#define TRIES_CONFIRMED	10	/* short trips must not retire a working system */

#endif
