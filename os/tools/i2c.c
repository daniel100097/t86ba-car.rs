// Bring-up helper: scan an I2C bus or dump registers through /dev/i2c-N.
// i2c BUS              list addresses that answer a one-byte read
// i2c BUS ADDR REG LEN dump 8-bit registers
#include <fcntl.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>

static int rd(int fd, int addr, unsigned char reg, unsigned char *v, int with_reg)
{
	struct i2c_msg m[2] = { { addr, 0, 1, &reg }, { addr, I2C_M_RD, 1, v } };
	struct i2c_rdwr_ioctl_data d = { with_reg ? m : m + 1, with_reg ? 2 : 1 };

	return ioctl(fd, I2C_RDWR, &d);
}

int main(int argc, char **argv)
{
	char path[32];
	unsigned char v;
	int fd;

	if (argc != 2 && argc != 5)
		return 2;
	snprintf(path, sizeof(path), "/dev/i2c-%d", atoi(argv[1]));
	fd = open(path, O_RDWR);
	if (fd < 0) {
		perror(path);
		return 1;
	}
	if (argc == 2) {
		for (int a = 8; a < 0x78; a++)
			if (rd(fd, a, 0, &v, 0) >= 0)
				printf("0x%02x\n", a);
		return 0;
	}
	for (int r = strtol(argv[3], 0, 0), n = strtol(argv[4], 0, 0), i = 0; i < n; i++)
		if (rd(fd, strtol(argv[2], 0, 0), r + i, &v, 1) >= 0)
			printf("%02x=%02x%c", r + i, v, i % 16 == 15 ? '\n' : ' ');
	printf("\n");
	return 0;
}
