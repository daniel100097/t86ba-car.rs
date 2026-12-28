// Bring-up helper: list ALSA controls, or set one.
// amixer CARD            list
// amixer CARD ID VALUE   set every channel of a numeric or switch control
#include <fcntl.h>
#include <sound/asound.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>

int main(int argc, char **argv)
{
	char path[32];
	struct snd_ctl_elem_id ids[256];
	struct snd_ctl_elem_list l = { .space = 256, .pids = ids };
	int fd;

	if (argc != 2 && argc != 4)
		return 2;
	snprintf(path, sizeof(path), "/dev/snd/controlC%d", atoi(argv[1]));
	fd = open(path, O_RDWR);
	if (fd < 0 || ioctl(fd, SNDRV_CTL_IOCTL_ELEM_LIST, &l) < 0) {
		perror(path);
		return 1;
	}
	for (unsigned i = 0; i < l.used; i++) {
		struct snd_ctl_elem_info n = { .id = ids[i] };
		struct snd_ctl_elem_value v = { .id = ids[i] };

		if (argc == 4 && ids[i].numid != (unsigned)atoi(argv[2]))
			continue;
		if (ioctl(fd, SNDRV_CTL_IOCTL_ELEM_INFO, &n) < 0 || ioctl(fd, SNDRV_CTL_IOCTL_ELEM_READ, &v) < 0)
			continue;
		if (argc == 4) {
			for (unsigned c = 0; c < n.count; c++)
				if (n.type == SNDRV_CTL_ELEM_TYPE_ENUMERATED)
					v.value.enumerated.item[c] = atoi(argv[3]);
				else
					v.value.integer.value[c] = atoi(argv[3]);
			if (ioctl(fd, SNDRV_CTL_IOCTL_ELEM_WRITE, &v) < 0)
				perror("write");
			ioctl(fd, SNDRV_CTL_IOCTL_ELEM_READ, &v);
		}
		printf("%3u %-44s x%u ", ids[i].numid, n.id.name, n.count);
		if (n.type == SNDRV_CTL_ELEM_TYPE_ENUMERATED) {
			for (unsigned k = 0; k < n.value.enumerated.items; k++) {
				struct snd_ctl_elem_info e = { .id = ids[i] };

				e.value.enumerated.item = k;
				ioctl(fd, SNDRV_CTL_IOCTL_ELEM_INFO, &e);
				printf("%s%s ", k == v.value.enumerated.item[0] ? "*" : "", e.value.enumerated.name);
			}
			printf("\n");
		} else {
			printf("%ld (%ld-%ld)\n", v.value.integer.value[0],
			       n.value.integer.min, n.value.integer.max);
		}
	}
	return 0;
}
