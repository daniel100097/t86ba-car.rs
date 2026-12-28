/*
 * Bluetooth bring-up test over the kernel management socket, no BlueZ needed.
 *
 *   bt-test info          adapter address, version, settings
 *   bt-test scan          power on, inquiry for 12 s, list devices
 *   bt-test pair [SECS]   power on, visible as "T86BA", accept pairing (default 120 s)
 *
 * The kernel does Secure Simple Pairing itself. Link keys are not stored.
 */
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define AF_BT 31
#define BTPROTO_HCI 1
#define CHANNEL_CONTROL 3
#define INDEX_NONE 0xffff

struct sockaddr_hci { uint16_t family, dev, channel; };
struct hdr { uint16_t op, index, len; } __attribute__((packed));

static int sk;
static uint16_t hci;

static void addr(const uint8_t *a)
{
	printf("%02X:%02X:%02X:%02X:%02X:%02X", a[5], a[4], a[3], a[2], a[1], a[0]);
}

static void name(const uint8_t *eir, unsigned len)
{
	for (unsigned i = 0; i + 1 < len && eir[i]; i += eir[i] + 1)
		if ((eir[i + 1] == 8 || eir[i + 1] == 9) && i + 1 + eir[i] <= len)
			printf(" \"%.*s\"", eir[i] - 1, eir + i + 2);
}

static void send_cmd(uint16_t op, uint16_t index, const void *data, uint16_t len)
{
	uint8_t buf[600];
	struct hdr h = { op, index, len };

	memcpy(buf, &h, sizeof(h));
	if (len)
		memcpy(buf + sizeof(h), data, len);
	if (write(sk, buf, sizeof(h) + len) < 0) {
		perror("mgmt write");
		exit(1);
	}
}

static void event(uint16_t ev, const uint8_t *d, unsigned len)
{
	switch (ev) {
	case 0x0009:	/* New Link Key: store_hint, addr, type, key type, ... */
		printf("PAIRED ");
		addr(d + 1);
		printf(" key type %u\n", d[8]);
		break;
	case 0x000b:	/* Device Connected */
		printf("connected ");
		addr(d);
		name(d + 13, len - 13);
		puts("");
		break;
	case 0x000c:
		printf("disconnected ");
		addr(d);
		printf(" reason %u\n", d[7]);
		break;
	case 0x000d:
		printf("connect failed ");
		addr(d);
		printf(" status %u\n", d[7]);
		break;
	case 0x000f:	/* User Confirmation Request: addr, type, hint, value */
		printf("confirm ");
		addr(d);
		printf(" code %06u, accepting\n", d[8] | d[9] << 8 | d[10] << 16 | (unsigned)d[11] << 24);
		send_cmd(0x001c, hci, d, 7);
		break;
	case 0x000e:	/* PIN Code Request, pre-2.1 devices only */
		printf("legacy PIN request ");
		addr(d);
		puts(", not supported");
		send_cmd(0x0017, hci, d, 7);
		break;
	case 0x0011:
		printf("AUTH FAILED ");
		addr(d);
		printf(" status %u\n", d[7]);
		break;
	case 0x0012:	/* Device Found: addr, type, rssi, flags, eir */
		printf("found ");
		addr(d);
		printf(" %s rssi %d", d[6] ? "LE" : "BR/EDR", (int8_t)d[7]);
		name(d + 14, len - 14);
		puts("");
		break;
	}
	fflush(stdout);
}

/* Handle events until TIMEOUT ms pass or the reply to OP arrives. */
static int run(int op, int timeout, uint8_t *out, unsigned size)
{
	struct timespec t;
	long end;
	uint8_t buf[1100];

	clock_gettime(CLOCK_MONOTONIC, &t);
	end = t.tv_sec * 1000 + t.tv_nsec / 1000000 + timeout;
	for (;;) {
		struct pollfd p = { sk, POLLIN, 0 };
		struct hdr h;
		long now;
		ssize_t n;

		clock_gettime(CLOCK_MONOTONIC, &t);
		now = t.tv_sec * 1000 + t.tv_nsec / 1000000;
		if (now >= end || poll(&p, 1, end - now) <= 0)
			return op ? -1 : 0;
		n = read(sk, buf, sizeof(buf));
		if (n < (ssize_t)sizeof(h))
			return -1;
		memcpy(&h, buf, sizeof(h));
		if ((h.op == 1 || h.op == 2) && n >= 9 && (buf[6] | buf[7] << 8) == op) {
			if (out && n - 9 > 0)
				memcpy(out, buf + 9, (size_t)(n - 9) < size ? (size_t)(n - 9) : size);
			return buf[8];
		}
		if (h.op > 2)
			event(h.op, buf + sizeof(h), n - sizeof(h));
	}
}

static int cmd(const char *what, uint16_t op, uint16_t index, const void *data, uint16_t len,
	       uint8_t *out, unsigned size)
{
	int r;

	send_cmd(op, index, data, len);
	r = run(op, 10000, out, size);
	if (r)
		printf("%s: %s %d\n", what, r < 0 ? "timeout" : "mgmt status", r);
	return r;
}

int main(int argc, char **argv)
{
	const char *mode = argc > 1 ? argv[1] : "info";
	struct sockaddr_hci a = { AF_BT, INDEX_NONE, CHANNEL_CONTROL };
	uint8_t r[300] = { 0 }, on = 1, off = 0, local[260] = "T86BA", cap = 1, bredr = 1;
	uint8_t disc[3] = { 1, 0, 0 }, cls[2] = { 4, 8 << 2 };	/* car audio */

	sk = socket(AF_BT, SOCK_RAW | SOCK_CLOEXEC, BTPROTO_HCI);
	if (sk < 0 || bind(sk, (void *)&a, sizeof(a))) {
		perror("Bluetooth socket");
		return 1;
	}
	if (cmd("index list", 0x0003, INDEX_NONE, NULL, 0, r, sizeof(r)))
		return 1;
	if (!(r[0] | r[1] << 8)) {
		puts("no adapter, see dmesg | grep -i blue");
		return 1;
	}
	hci = r[2] | r[3] << 8;
	if (cmd("info", 0x0004, hci, NULL, 0, r, sizeof(r)))
		return 1;
	printf("hci%u ", hci);
	addr(r);
	printf(" version %u manufacturer %u supported 0x%x current 0x%x\n", r[6], r[7] | r[8] << 8,
	       r[9] | r[10] << 8 | r[11] << 16, r[13] | r[14] << 8 | r[15] << 16);
	if (!strcmp(mode, "info"))
		return 0;

	cmd("power off", 0x0005, hci, &off, 1, NULL, 0);
	cmd("SSP", 0x000b, hci, &on, 1, NULL, 0);
	cmd("class", 0x000e, hci, cls, 2, NULL, 0);
	cmd("name", 0x000f, hci, local, sizeof(local), NULL, 0);
	cmd("IO capability", 0x0018, hci, &cap, 1, NULL, 0);	/* DisplayYesNo */
	if (cmd("power on", 0x0005, hci, &on, 1, NULL, 0))
		return 1;
	puts("powered on");
	if (!strcmp(mode, "scan")) {
		if (cmd("scan", 0x0023, hci, &bredr, 1, NULL, 0))
			return 1;
		run(0, 12000, NULL, 0);
	} else if (!strcmp(mode, "pair")) {
		int secs = argc > 2 ? atoi(argv[2]) : 120;

		cmd("bondable", 0x0009, hci, &on, 1, NULL, 0);
		cmd("connectable", 0x0007, hci, &on, 1, NULL, 0);
		if (cmd("discoverable", 0x0006, hci, disc, 3, NULL, 0))
			return 1;
		puts("visible as T86BA, pair from the phone now");
		fflush(stdout);
		run(0, secs * 1000, NULL, 0);
	}
	return 0;
}
