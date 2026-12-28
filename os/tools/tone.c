// Bring-up helper: play a sine tone on an ALSA card without libasound.
// tone CARD SECONDS HZ
#include <fcntl.h>
#include <math.h>
#include <sound/asound.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>

#define RATE 48000
#define PERIOD 1024

static void set(struct snd_pcm_hw_params *p, int n, unsigned v)
{
	struct snd_interval *i = &p->intervals[n - SNDRV_PCM_HW_PARAM_FIRST_INTERVAL];

	i->min = i->max = v;
	i->integer = 1;
	p->rmask |= 1 << n;
}

int main(int argc, char **argv)
{
	static short buf[PERIOD * 2];
	struct snd_pcm_hw_params p = {};
	struct snd_pcm_sw_params s = {};
	char path[32];
	double t = 0;
	int fd;

	if (argc != 4)
		return 2;
	snprintf(path, sizeof(path), "/dev/snd/pcmC%dD0p", atoi(argv[1]));
	fd = open(path, O_RDWR);
	if (fd < 0) {
		perror(path);
		return 1;
	}
	for (int i = 0; i <= SNDRV_PCM_HW_PARAM_LAST_MASK - SNDRV_PCM_HW_PARAM_FIRST_MASK; i++)
		memset(&p.masks[i], 0xff, sizeof(p.masks[i]));
	for (int i = 0; i <= SNDRV_PCM_HW_PARAM_LAST_INTERVAL - SNDRV_PCM_HW_PARAM_FIRST_INTERVAL; i++)
		p.intervals[i].max = ~0u;
	memset(&p.masks[0], 0, sizeof(p.masks[0]));
	p.masks[0].bits[0] = 1 << SNDRV_PCM_ACCESS_RW_INTERLEAVED;
	memset(&p.masks[1], 0, sizeof(p.masks[1]));
	p.masks[1].bits[0] = 1 << SNDRV_PCM_FORMAT_S16_LE;
	p.rmask = ~0u;
	p.info = ~0u;
	set(&p, SNDRV_PCM_HW_PARAM_CHANNELS, 2);
	set(&p, SNDRV_PCM_HW_PARAM_RATE, RATE);
	set(&p, SNDRV_PCM_HW_PARAM_PERIOD_SIZE, PERIOD);
	set(&p, SNDRV_PCM_HW_PARAM_PERIODS, 4);
	if (ioctl(fd, SNDRV_PCM_IOCTL_HW_PARAMS, &p) < 0) {
		perror("hw_params");
		return 1;
	}
	s.avail_min = PERIOD;
	s.start_threshold = PERIOD;
	s.stop_threshold = s.boundary = PERIOD * 4;
	while (s.boundary * 2 <= 0x7fffffff - PERIOD * 4)
		s.boundary *= 2;
	s.period_step = 1;
	if (ioctl(fd, SNDRV_PCM_IOCTL_SW_PARAMS, &s) < 0 || ioctl(fd, SNDRV_PCM_IOCTL_PREPARE) < 0) {
		perror("prepare");
		return 1;
	}
	for (int n = atoi(argv[2]) * RATE / PERIOD; n > 0; n--) {
		struct snd_xferi x = { .buf = buf, .frames = PERIOD };

		for (int i = 0; i < PERIOD; i++, t += 2 * M_PI * atof(argv[3]) / RATE)
			buf[2 * i] = buf[2 * i + 1] = 8000 * sin(t);
		if (ioctl(fd, SNDRV_PCM_IOCTL_WRITEI_FRAMES, &x) < 0) {
			perror("write");
			ioctl(fd, SNDRV_PCM_IOCTL_PREPARE);
		}
	}
	ioctl(fd, SNDRV_PCM_IOCTL_DRAIN);
	return 0;
}
