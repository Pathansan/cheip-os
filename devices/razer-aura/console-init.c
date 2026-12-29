// SPDX-License-Identifier: GPL-2.0-only
// Diagnostic initramfs only. One-way USB ACM heartbeat, no command interface.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/utsname.h>
#include <unistd.h>

static int logfd = -1;

static void stop(const char *step)
{
	dprintf(logfd, "<3>aura-init: %s: %s\n", step, strerror(errno));
	for (;;)
		sleep(60);
}

static void put(const char *path, const char *value)
{
	int fd = open(path, O_WRONLY | O_CLOEXEC);
	if (fd < 0 || write(fd, value, strlen(value)) != (ssize_t)strlen(value))
		stop(path);
	if (close(fd))
		stop(path);
}

static void directory(const char *path)
{
	if (mkdir(path, 0755) && errno != EEXIST)
		stop(path);
}

static void bind_usb(void)
{
	directory("usb_gadget/aura");
	if (chdir("usb_gadget/aura"))
		stop("gadget");
	/* Generic Linux composite gadget IDs for local prototyping only. */
	put("idVendor", "0x1d6b");
	put("idProduct", "0x0104");
	directory("strings/0x409");
	put("strings/0x409/manufacturer", "Linux");
	put("strings/0x409/product", "Aura console experiment");
	directory("configs/c.1");
	directory("functions/acm.usb0");
	if (symlink("functions/acm.usb0", "configs/c.1/acm.usb0"))
		stop("link ACM");
	dprintf(logfd, "<6>aura-init: ACM function configured\n");

	for (int attempt = 0; attempt < 60; ++attempt) {
		DIR *dir = opendir("/sys/class/udc");
		if (dir) {
			struct dirent *e;
			while ((e = readdir(dir))) {
				if (strcmp(e->d_name, "a600000.usb"))
					continue;
				put("UDC", e->d_name);
				closedir(dir);
				return;
			}
			closedir(dir);
		}
		sleep(1);
	}
	errno = ENODEV;
	stop("primary DWC3 controller");
}

int main(void)
{
	struct utsname info;

	if (getpid() != 1)
		return 2;
	if (mount("devtmpfs", "/dev", "devtmpfs", 0, NULL))
		stop("devtmpfs");
	logfd = open("/dev/kmsg", O_WRONLY | O_CLOEXEC);
	if (mount("sysfs", "/sys", "sysfs", 0, NULL))
		stop("sysfs");
	if (mount("configfs", "/config", "configfs", 0, NULL) || chdir("/config"))
		stop("configfs");
	if (uname(&info))
		stop("uname");
	dprintf(logfd, "<6>aura-init: Linux %s, waiting for USB\n", info.release);
	bind_usb();
	signal(SIGPIPE, SIG_IGN);
	for (;;) {
		int fd = open("/dev/ttyGS0", O_WRONLY | O_NOCTTY | O_NONBLOCK);
		if (fd >= 0) {
			dprintf(fd, "aura: Linux %s %s initramfs alive\r\n",
				info.release, info.machine);
			close(fd);
		}
		sleep(3);
	}
}
