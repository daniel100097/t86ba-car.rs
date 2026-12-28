// Bring-up helper: read or write 32-bit SoC registers through /dev/mem.
// regs ADDR LEN      dump LEN bytes as "address value" lines
// regs ADDR = VALUE  write one register
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <unistd.h>

static volatile uint32_t *map(int fd, uint32_t addr, int prot)
{
	uint8_t *p = mmap(0, 0x1000, prot, MAP_SHARED, fd, addr & ~0xfffu);

	if (p == MAP_FAILED) {
		perror("mmap");
		exit(1);
	}
	return (volatile uint32_t *)(p + (addr & 0xffc));
}

int main(int argc, char **argv)
{
	int fd = open("/dev/mem", O_RDWR | O_SYNC);
	uint32_t addr, end;

	if (fd < 0 || argc < 3) {
		fprintf(stderr, "usage: regs ADDR LEN | regs ADDR = VALUE\n");
		return 2;
	}
	addr = strtoul(argv[1], 0, 0) & ~3u;
	if (argv[2][0] == '=' && argc == 4) {
		*map(fd, addr, PROT_READ | PROT_WRITE) = strtoul(argv[3], 0, 0);
		return 0;
	}
	end = addr + strtoul(argv[2], 0, 0);
	while (addr < end) {
		volatile uint32_t *p = map(fd, addr, PROT_READ);
		uint32_t i, n = (0x1000 - (addr & 0xfff)) / 4;

		for (i = 0; i < n && addr < end; i++, addr += 4)
			printf("%08x %08x\n", addr, p[i]);
		munmap((void *)((uintptr_t)p & ~0xfffu), 0x1000);
	}
	return 0;
}
