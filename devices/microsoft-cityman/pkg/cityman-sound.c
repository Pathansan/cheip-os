// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * Sound paths of the Lumia 950 XL: loads the tuning of the phone, moves the
 * sound to headphones while they are plugged in, and carries phone calls. The
 * modem's voice runs on the audio DSP by itself while the "CS-Voice" streams
 * are open; here they are only held open. After the call audio service of the
 * LineageOS port (giannoccarol): the streams close and open again when the
 * call moves, a path added under a running stream stays silent.
 *
 * Commands, one per line, into /run/cityman-sound:
 *   call earpiece | call speaker    a call starts, or moves
 *   route earpiece | route speaker  moves a call, nothing without one
 *   call off
 *   mute on | mute off
 *   volume 0..5                     of the call, 0 is the loudest, 3 dB apart
 */
#include <alsa/asoundlib.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <linux/input.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <syslog.h>
#include <unistd.h>

#define FIFO	"/run/cityman-sound"
#define CONF	"/usr/share/cheip/cityman-sound.conf"
#define CAL	"/var/lib/cheip/cityman-cal/"

enum { OUT_NONE, OUT_PHONES, OUT_HEADSET };
enum { CALL_NONE, CALL_EARPIECE, CALL_SPEAKER };

static const char *conf = CONF;
static char card[32], voice[32];
static snd_ctl_t *ctl;
static snd_pcm_t *held[2];
static volatile sig_atomic_t stop;

static void on_signal(int sig)
{
	(void)sig;
	stop = 1;
}

/*
 * The files are for the driver as they are. snd_ctl_elem_tlv_write() cannot
 * write them: it takes the header of a TLV along with the data, and the driver
 * then refuses the file.
 */
struct raw_tlv {
	unsigned int numid, length;
	unsigned char data[];
};
#define RAW_TLV_WRITE	_IOWR('U', 0x1b, struct raw_tlv)

static int set_file(snd_ctl_elem_id_t *id, const char *name)
{
	char path[256];
	struct raw_tlv *tlv;
	struct pollfd p;
	long size;
	int ret = -EIO;
	FILE *f;

	snprintf(path, sizeof(path), CAL "%s", name);
	f = fopen(path, "rb");
	if (!f)
		return 0;
	fseek(f, 0, SEEK_END);
	size = ftell(f);
	rewind(f);
	tlv = size > 0 ? malloc(sizeof(*tlv) + size) : NULL;
	if (tlv && fread(tlv->data, 1, size, f) == (size_t)size &&
	    snd_ctl_poll_descriptors(ctl, &p, 1) == 1) {
		tlv->numid = snd_ctl_elem_id_get_numid(id);
		tlv->length = size;
		ret = ioctl(p.fd, RAW_TLV_WRITE, tlv) ? -errno : 0;
	}
	free(tlv);
	fclose(f);
	return ret;
}

static int set_ctl(const char *name, const char *value)
{
	snd_ctl_elem_id_t *id;
	snd_ctl_elem_info_t *info;
	snd_ctl_elem_value_t *val;
	int ret;

	snd_ctl_elem_id_alloca(&id);
	snd_ctl_elem_info_alloca(&info);
	snd_ctl_elem_value_alloca(&val);
	snd_ctl_elem_id_set_interface(id, SND_CTL_ELEM_IFACE_MIXER);
	snd_ctl_elem_id_set_name(id, name);
	snd_ctl_elem_info_set_id(info, id);
	ret = snd_ctl_elem_info(ctl, info);
	if (ret)
		return ret;
	snd_ctl_elem_info_get_id(info, id);
	if (value[0] == '@')
		return set_file(id, value + 1);
	snd_ctl_elem_value_set_id(val, id);
	ret = snd_ctl_ascii_value_parse(ctl, val, info, value);
	return ret ? ret : snd_ctl_elem_write(ctl, val);
}

static void apply(const char *fmt, ...)
{
	char section[48], line[256], cur[48] = "";
	va_list ap;
	FILE *f = fopen(conf, "r");

	va_start(ap, fmt);
	vsnprintf(section, sizeof(section), fmt, ap);
	va_end(ap);
	if (!f) {
		syslog(LOG_ERR, "%s: %m", conf);
		return;
	}
	while (fgets(line, sizeof(line), f)) {
		char *eq;
		int ret;

		line[strcspn(line, "\r\n")] = 0;
		if (!line[0] || line[0] == '#')
			continue;
		if (line[0] == '[') {
			snprintf(cur, sizeof(cur), "%.*s", (int)strcspn(line + 1, "]"), line + 1);
			continue;
		}
		eq = strchr(line, '=');
		if (!eq || strcmp(cur, section))
			continue;
		*eq = 0;
		ret = set_ctl(line, eq + 1);
		if (ret < 0)
			syslog(LOG_WARNING, "[%s] %s=%s: %s", section, line, eq + 1, snd_strerror(ret));
	}
	fclose(f);
}

/* In the tuning of the phone step 10 is the loudest and each below it 3 dB less */
static void set_volume(int volume)
{
	char step[4];
	int ret;

	snprintf(step, sizeof(step), "%d", 10 - volume);
	ret = set_ctl("Voice Rx Volume Step", step);
	if (ret < 0)
		syslog(LOG_WARNING, "volume of the call: %s", snd_strerror(ret));
}

static void voice_close(void)
{
	for (int i = 1; i >= 0; i--) {
		if (held[i])
			snd_pcm_close(held[i]);
		held[i] = NULL;
	}
}

static void voice_open(void)
{
	static const snd_pcm_stream_t dir[] = { SND_PCM_STREAM_PLAYBACK, SND_PCM_STREAM_CAPTURE };

	for (int i = 0; i < 2; i++) {
		int ret = -1;

		/* the voice services of the DSP can come later than the card */
		for (int n = 0; n < 10 && !stop; n++) {
			ret = snd_pcm_open(&held[i], voice, dir[i], 0);
			if (!ret)
				ret = snd_pcm_set_params(held[i], SND_PCM_FORMAT_S16_LE,
							 SND_PCM_ACCESS_RW_INTERLEAVED, 1, 8000, 0, 500000);
			if (!ret)
				break;
			if (held[i])
				snd_pcm_close(held[i]);
			held[i] = NULL;
			usleep(300000);
		}
		if (ret)
			syslog(LOG_ERR, "call %s: %s", i ? "microphone" : "sound", snd_strerror(ret));
	}
}

static const char *call_path(int call, int out)
{
	if (call == CALL_NONE)
		return NULL;
	if (call == CALL_SPEAKER)
		return "speaker";
	return out == OUT_HEADSET ? "headset" : out == OUT_PHONES ? "headphones" : "earpiece";
}

/* The card is found by its call stream, its number and name do not matter */
static bool find_card(void)
{
	char line[128];
	unsigned int c, d;
	bool ok = false;
	FILE *f = fopen("/proc/asound/pcm", "r");

	while (f && fgets(line, sizeof(line), f)) {
		if (strstr(line, "CS-Voice") && sscanf(line, "%u-%u:", &c, &d) == 2) {
			snprintf(card, sizeof(card), "hw:%u", c);
			snprintf(voice, sizeof(voice), "hw:%u,%u", c, d);
			ok = true;
		}
	}
	if (f)
		fclose(f);
	return ok;
}

static int find_jack(void)
{
	for (int i = 0; i < 32; i++) {
		char path[32], name[128] = "";
		int fd;

		snprintf(path, sizeof(path), "/dev/input/event%d", i);
		fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
		if (fd < 0)
			continue;
		if (ioctl(fd, EVIOCGNAME(sizeof(name) - 1), name) >= 0 && strstr(name, "Headset Jack"))
			return fd;
		close(fd);
	}
	return -1;
}

static int read_jack(int fd)
{
	unsigned long sw[2] = { 0 };

	if (fd < 0 || ioctl(fd, EVIOCGSW(sizeof(sw)), sw) < 0 || !(sw[0] & 1UL << SW_HEADPHONE_INSERT))
		return OUT_NONE;
	return sw[0] & 1UL << SW_MICROPHONE_INSERT ? OUT_HEADSET : OUT_PHONES;
}

static int open_fifo(void)
{
	struct group *g = getgrnam("audio");
	int fd;

	unlink(FIFO);
	if (mkfifo(FIFO, 0660))
		return -1;
	if (chown(FIFO, 0, g ? g->gr_gid : 0) || chmod(FIFO, 0660))
		syslog(LOG_WARNING, FIFO ": %m");
	/* also open for writing, so that it does not end with every writer */
	fd = open(FIFO, O_RDWR | O_NONBLOCK | O_CLOEXEC);
	return fd;
}

int main(int argc, char **argv)
{
	int fifo, jack, out = -1, call = CALL_NONE, volume = 1;
	bool mute = false;
	const char *path = NULL;
	struct sigaction sa = { .sa_handler = on_signal };
	struct pollfd p[3];

	if (argc > 1)
		conf = argv[1];
	openlog("cityman-sound", 0, LOG_DAEMON);
	sigaction(SIGTERM, &sa, NULL);
	sigaction(SIGINT, &sa, NULL);
	for (int n = 0; !find_card(); n++) {
		if (stop || n > 60)
			return 1;
		sleep(1);
	}
	if (snd_ctl_open(&ctl, card, SND_CTL_NONBLOCK) || snd_ctl_subscribe_events(ctl, 1))
		return 1;
	fifo = open_fifo();
	if (fifo < 0)
		return 1;
	apply("init");
	jack = find_jack();
	if (jack < 0)
		syslog(LOG_WARNING, "no headphone jack");

	while (!stop) {
		int now = read_jack(jack), want_call = call, want_volume = volume;
		bool want_mute = mute;
		char buf[512], *line, *save = NULL;
		const char *want;
		ssize_t n = read(fifo, buf, sizeof(buf) - 1);

		if (n > 0) {
			buf[n] = 0;
			for (line = strtok_r(buf, "\n", &save); line; line = strtok_r(NULL, "\n", &save)) {
				if (!strcmp(line, "call off"))
					want_call = CALL_NONE;
				else if (!strcmp(line, "call earpiece") || (want_call && !strcmp(line, "route earpiece")))
					want_call = CALL_EARPIECE;
				else if (!strcmp(line, "call speaker") || (want_call && !strcmp(line, "route speaker")))
					want_call = CALL_SPEAKER;
				else if (!strncmp(line, "mute ", 5))
					want_mute = !strcmp(line + 5, "on");
				else if (!strncmp(line, "volume ", 7) && line[7] >= '0' && line[7] <= '5')
					want_volume = line[7] - '0';
			}
		}
		if (now != out)
			syslog(LOG_INFO, "output: %s", now == OUT_HEADSET ? "headset" : now ? "headphones" : "loudspeaker");
		want = call_path(want_call, now);
		if (path && path != want) {
			voice_close();
			apply("call-%s-off", path);
		}
		/* the new output first: a stream without any stops */
		if (now != out) {
			if ((now > 0) != (out > 0) || out < 0) {
				apply(now ? "headphones-on" : "speaker-on");
				if (out >= 0 || !now)
					apply(now ? "speaker-off" : "headphones-off");
				else
					apply("speaker-off");
			}
			apply(now == OUT_HEADSET ? "headset-mic" : "mic");
		}
		if (path != want) {
			if (want) {
				apply("call-%s-on", want);
				voice_open();
				syslog(LOG_INFO, "call: %s", want);
				/* the DSP takes both only in a call */
				set_volume(want_volume);
				set_ctl("Voice Tx Mute", want_mute ? "1" : "0");
			} else {
				set_ctl("Voice Tx Mute", "0");
				want_mute = false;
				apply(now == OUT_HEADSET ? "headset-mic" : "mic");
				syslog(LOG_INFO, "call: off");
			}
		} else if (want) {
			if (want_mute != mute)
				set_ctl("Voice Tx Mute", want_mute ? "1" : "0");
			if (want_volume != volume)
				set_volume(want_volume);
		}
		path = want;
		out = now;
		call = want_call;
		mute = want_call ? want_mute : false;
		volume = want_volume;

		p[0] = (struct pollfd){ .fd = fifo, .events = POLLIN };
		p[1] = (struct pollfd){ .fd = jack, .events = POLLIN };
		snd_ctl_poll_descriptors(ctl, &p[2], 1);
		if (poll(p, 3, -1) < 0)
			continue;
		if (p[1].revents & (POLLERR | POLLHUP)) {
			close(jack);
			jack = -1;
		} else if (p[1].revents) {
			struct input_event ev[16];

			/* the plug slides in: headphones first, then the microphone */
			usleep(250000);
			while (read(jack, ev, sizeof(ev)) > 0)
				;
		}
		if (p[2].revents) {
			snd_ctl_event_t *ev;
			int ret;

			snd_ctl_event_alloca(&ev);
			while ((ret = snd_ctl_read(ctl, ev)) > 0)
				;
			/* the DSP restarted: let go of the card, and start again */
			if (p[2].revents & (POLLERR | POLLHUP) || (ret < 0 && ret != -EAGAIN)) {
				syslog(LOG_ERR, "the sound card went away");
				voice_close();
				return 1;
			}
		}
	}
	voice_close();
	if (path)
		apply("call-%s-off", path);
	unlink(FIFO);
	return 0;
}
