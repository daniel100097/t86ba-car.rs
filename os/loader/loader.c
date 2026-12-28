// SPDX-License-Identifier: GPL-2.0-only
/*
 * Second stage for the T86BA. boot0 initialises DRAM and starts this file as if
 * it were Linux. It picks the newest intact slot in SPI NOR, gives a new one
 * three attempts to become healthy and otherwise falls back to the other one.
 * With nothing bootable it resets into FEL, the USB recovery mode.
 */
#include <stddef.h>
#include <stdint.h>
#include "slot.h"

#define KERNEL_ADDR	0x41000000
#define DTB_ADDR	0x42800000
#define LOG_ADDR	0x47ff1000	/* reserved in the device tree, readable over FEL */

#define CCU		0x03001000
#define PIO		0x0300b000
#define SPI		0x05010000
#define WDT		0x030090a0

#define readl(a)	(*(volatile uint32_t *)(a))
#define writel(v, a)	(*(volatile uint32_t *)(a) = (v))
#define readb(a)	(*(volatile uint8_t *)(a))
#define writeb(v, a)	(*(volatile uint8_t *)(a) = (v))

extern void __attribute__((noreturn)) start_linux(uint32_t kernel, uint32_t dtb);

static uint32_t ticks(void)
{
	uint32_t lo, hi;

	asm volatile("isb; mrrc p15, 0, %0, %1, c14" : "=r"(lo), "=r"(hi));
	return lo;	/* 24 MHz */
}

static void udelay(uint32_t us)
{
	uint32_t t = ticks();

	while (ticks() - t < us * 24)
		;
}

static void puts(const char *s)
{
	uint32_t n = readl(LOG_ADDR);

	while (*s && n < 4000)
		writeb(*s++, LOG_ADDR + 4 + n++);
	writel(n, LOG_ADDR);
}

static void puthex(const char *s, uint32_t v)
{
	char b[10];

	for (int i = 0; i < 8; i++)
		b[i] = "0123456789abcdef"[v >> (28 - 4 * i) & 15];
	b[8] = '\n';
	b[9] = 0;
	puts(s);
	puts(b);
}

static void watchdog(uint32_t mode)
{
	writel(1, WDT + 0x14);			/* reset the whole system */
	writel(mode << 4 | 1, WDT + 0x18);
	writel(0xa57 << 1 | 1, WDT + 0x10);
}

static void __attribute__((noreturn)) recovery(void)
{
	puts("no bootable slot, entering FEL\n");
	writel(0, RTC_TRIES);
	writel(RTC_FEL_MAGIC, RTC_FEL_FLAG);
	watchdog(1);
	for (;;)
		;
}

/* mode 0, chip select 0 under manual control */
#define CS_LOW		(1 << 6 | 1 << 2)

static void flash_init(void)
{
	writel((readl(PIO + 0x48) & ~0xffffff) | 0x444444, PIO + 0x48);	/* PC0-PC5 */
	writel(0x81000005, CCU + 0x940);				/* 600 MHz / 6 */
	writel(readl(CCU + 0x96c) & ~(1 << 16), CCU + 0x96c);
	writel(readl(CCU + 0x96c) | 1 << 16 | 1, CCU + 0x96c);
	writel(1U << 31, SPI + 0x04);
	while (readl(SPI + 0x04) & 1U << 31)
		;
	writel(1 << 7 | 1 << 1 | 1, SPI + 0x04);			/* master */
	writel(1 << 12, SPI + 0x24);					/* 50 MHz */
}

static void flash_xfer(const uint8_t *tx, uint32_t txlen, uint32_t rx, uint32_t rxlen)
{
	uint32_t fifo;

	writel(1U << 31 | 1 << 15, SPI + 0x18);
	while (readl(SPI + 0x18) & (1U << 31 | 1 << 15))
		;
	writel(txlen + rxlen, SPI + 0x30);
	writel(txlen, SPI + 0x34);
	writel(txlen, SPI + 0x38);
	for (uint32_t i = 0; i < txlen; i++)
		writeb(tx[i], SPI + 0x200);
	/* bit 8 drops what comes in while only sending */
	writel(CS_LOW | (rxlen ? 0 : 1 << 8) | 1U << 31, SPI + 0x08);
	while (rxlen) {
		fifo = readl(SPI + 0x1c) & 0xff;
		if (fifo >= 4 && rxlen >= 4) {
			writel(readl(SPI + 0x300), rx);
			rx += 4;
			rxlen -= 4;
		} else if (fifo && rxlen < 4) {
			writeb(readb(SPI + 0x300), rx++);
			rxlen--;
		}
	}
	while (readl(SPI + 0x08) & 1U << 31)
		;
}

static void flash_read(uint32_t from, uint32_t to, uint32_t len)
{
	while (len) {
		uint32_t n = len > 0x100000 ? 0x100000 : len;
		uint8_t cmd[] = { 0x0b, from >> 16, from >> 8, from, 0 };

		flash_xfer(cmd, sizeof(cmd), 0, 0);
		flash_xfer(0, 0, to, n);
		writel(CS_LOW | 1 << 7, SPI + 0x08);	/* CS high */
		udelay(1);
		from += n;
		to += n;
		len -= n;
	}
}

static uint32_t crc32(uint32_t addr, uint32_t len)
{
	static uint32_t table[256];
	uint32_t crc = ~0U;

	if (!table[1])
		for (uint32_t i = 0; i < 256; i++) {
			uint32_t c = i;

			for (int k = 0; k < 8; k++)
				c = c >> 1 ^ (c & 1 ? 0xedb88320 : 0);
			table[i] = c;
		}
	for (; len >= 4; len -= 4, addr += 4) {
		uint32_t w = readl(addr);

		for (int k = 0; k < 4; k++, w >>= 8)
			crc = crc >> 8 ^ table[(crc ^ w) & 0xff];
	}
	while (len--)
		crc = crc >> 8 ^ table[(crc ^ readb(addr++)) & 0xff];
	return ~crc;
}

static int slot_header(int i, struct slot *s)
{
	flash_read(i ? SLOT_B : SLOT_A, (uint32_t)s, sizeof(*s));
	return s->magic == SLOT_MAGIC &&
	       s->header_crc == crc32((uint32_t)s, offsetof(struct slot, header_crc)) &&
	       s->kernel_len && s->kernel_len <= SLOT_ROOTFS - SLOT_KERNEL &&
	       s->dtb_len && s->dtb_off >= SLOT_KERNEL && s->dtb_len <= 0x10000 &&
	       s->dtb_off <= SLOT_ROOTFS - s->dtb_len;
}

/* The kernel command line has placeholders for the slot it was loaded from. */
static void patch(uint32_t dtb, uint32_t len, const char *key, char value)
{
	uint32_t n = 0;

	while (key[n])
		n++;
	for (uint32_t i = 0; i + n < len; i++) {
		uint32_t k = 0;

		while (k < n && readb(dtb + i + k) == (uint8_t)key[k])
			k++;
		if (k == n && readb(dtb + i + n) == '@')
			writeb(value, dtb + i + n);
	}
}

static int load(int i, const struct slot *s)
{
	uint32_t base = i ? SLOT_B : SLOT_A;

	flash_read(base + SLOT_KERNEL, KERNEL_ADDR, s->kernel_len);
	flash_read(base + s->dtb_off, DTB_ADDR, s->dtb_len);
	if (crc32(KERNEL_ADDR, s->kernel_len) != s->kernel_crc ||
	    crc32(DTB_ADDR, s->dtb_len) != s->dtb_crc) {
		puthex("bad checksum, slot ", i);
		return 0;
	}
	patch(DTB_ADDR, s->dtb_len, "root=/dev/mtdblock", '3' + i);
	patch(DTB_ADDR, s->dtb_len, "car.slot=", 'a' + i);
	return 1;
}

void __attribute__((noreturn)) loader(void)
{
	struct slot s[2];
	uint32_t t = ticks(), state = readl(RTC_TRIES), tries = 0, fallback = 0;
	int ok[2], i;

	watchdog(0xb);	/* 16 s, Linux takes over */
	writel(0, LOG_ADDR);
	puthex("car.rs loader, state ", state);
	flash_init();
	ok[0] = slot_header(0, &s[0]);
	ok[1] = slot_header(1, &s[1]);

	i = ok[1] && (!ok[0] || s[1].sequence > s[0].sequence);
	if ((state & 0xffff0000) == TRIES_MAGIC) {
		i = state >> 8 & 1;
		fallback = state & TRIES_FALLBACK;
		tries = state & 0xff;
	}
	for (;;) {
		uint32_t max = s[i].confirmed ? TRIES_MAX : TRIES_CONFIRMED;

		if (ok[i] && tries < max && load(i, &s[i])) {
			writel(TRIES_MAGIC | fallback | i << 8 | (tries + 1), RTC_TRIES);
			puthex("starting slot ", i);
			puthex("microseconds ", (ticks() - t) / 24);
			start_linux(KERNEL_ADDR, DTB_ADDR);
		}
		puthex("giving up on slot ", i);
		if (fallback)
			recovery();
		fallback = TRIES_FALLBACK;
		tries = 0;
		i ^= 1;
	}
}
