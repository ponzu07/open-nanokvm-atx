// SPDX-License-Identifier: GPL-2.0
/*
 * USBのパッチを、実機なしで試す。QEMUの中の1つのカーネルがKVMとPCの両方になり、dummy_hcdが
 * 間をつなぐ。このプログラムは、そのinitとして動く。
 */
#include <errno.h>
#include <fcntl.h>
#include <glob.h>
#include <linux/input.h>
#include <linux/usbdevice_fs.h>
#include <linux/userfaultfd.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/klog.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define GADGET	"/config/usb_gadget/g"
#define DRIVE	"functions/mass_storage.0/lun.0/"
#define PC	"/sys/bus/usb/devices/1-1"
#define PC_PORT	"/sys/bus/usb/devices/1-0:1.0/usb1-port1/disable"

/* 製品のキーボードと同じ記述子。ちょうど64バイトなので、制御転送の終わり方も試せる。 */
static const char keyboard[] = {
	0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01,
	0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x75, 0x08, 0x95, 0x01, 0x81, 0x01, 0x05, 0x08, 0x19, 0x01,
	0x29, 0x05, 0x75, 0x01, 0x95, 0x05, 0x91, 0x02, 0x75, 0x03, 0x95, 0x01, 0x91, 0x01, 0x05, 0x07,
	0x19, 0x00, 0x29, 0xe7, 0x15, 0x00, 0x26, 0xe7, 0x00, 0x75, 0x08, 0x95, 0x06, 0x81, 0x00, 0xc0,
};

static int failed;

static void check(const char *name, bool ok)
{
	printf("%s %s\n", ok ? "ok" : "NG", name);
	failed += !ok;
}

/* --- 小さな道具 ------------------------------------------------------------ */

static long now(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* 条件が成り立つまで、長くてもmsだけ待つ。 */
#define WAIT(ms, condition) ({						\
	long end = now() + (ms);					\
	bool met;							\
									\
	while (!(met = (condition)) && now() < end)			\
		usleep(2000);						\
	met;								\
})

static void put_bytes(const char *path, const char *data, size_t size)
{
	int fd = open(path, O_WRONLY | O_CREAT, 0644);

	if (write(fd, data, size) != size) {
		printf("%sに書けない: %m\n", path);
		failed++;
	}
	close(fd);
}

static void put(const char *path, const char *text)
{
	put_bytes(path, text, strlen(text));
}

static const char *get(const char *path)
{
	static char text[64];
	int fd = open(path, O_RDONLY);
	int size = read(fd, text, sizeof(text) - 1);

	close(fd);
	text[size < 0 ? 0 : size] = '\0';
	return text;
}

static bool is(const char *path, const char *text)
{
	return !strncmp(get(path), text, strlen(text));
}

/* 形に合う最初のファイル。現れるまで待つ。 */
static const char *find(const char *pattern)
{
	static char path[256];
	glob_t found;

	path[0] = '\0';
	if (WAIT(5000, !glob(pattern, 0, NULL, &found))) {
		strcpy(path, found.gl_pathv[0]);
		globfree(&found);
	}
	return path;
}

static bool logged(const char *text)
{
	static char log[1 << 20];
	int size = klogctl(3, log, sizeof(log) - 1);

	log[size < 0 ? 0 : size] = '\0';
	return strstr(log, text);
}

/* --- KVMの側 --------------------------------------------------------------- */

static void make(void)
{
	mkdir(GADGET, 0755);
	chdir(GADGET);
	put("idVendor", "0x1d6b");
	put("idProduct", "0x0104");
	put("max_speed", "full-speed");
	mkdir("configs/c.1", 0755);
	put("configs/c.1/bmAttributes", "0xa0");
}

static void plug(void)
{
	put("UDC", "dummy_udc.0");
	WAIT(5000, is(PC "/bConfigurationValue", "1"));
}

static void plug_keyboards(const char *wakeup)
{
	make();
	for (int i = 0; i < 2; i++) {
		const char *function = i ? "functions/hid.1" : "functions/hid.0";

		mkdir(function, 0755);
		chdir(function);
		put("subclass", "1");
		put("protocol", "1");
		put("report_length", "8");
		put("interval", "1");
		put("no_out_endpoint", "1");
		put("wakeup_on_write", wakeup);
		put_bytes("report_desc", keyboard, sizeof(keyboard));
		chdir(GADGET);
		symlink(function, i ? "configs/c.1/hid.1" : "configs/c.1/hid.0");
	}
	plug();
	/* KVMは0.5秒に1度しか起こそうとしないので、それより長く起きている。 */
	put(PC "/power/autosuspend_delay_ms", "600");
}

static void plug_drive(const char *cdrom)
{
	make();
	mkdir("functions/mass_storage.0", 0755);
	put(DRIVE "inquiry_string", "KVM     Disk");
	put(DRIVE "inquiry_string_cdrom", "KVM     CD-ROM");
	put(DRIVE "ro", "1");
	put(DRIVE "cdrom", cdrom);
	put(DRIVE "file", "/image");
	symlink("functions/mass_storage.0", "configs/c.1/mass_storage.0");
	plug();
}

static void unplug(void)
{
	put("UDC", "\n");
	unlink("configs/c.1/hid.0");
	unlink("configs/c.1/hid.1");
	unlink("configs/c.1/mass_storage.0");
	rmdir("functions/hid.0");
	rmdir("functions/hid.1");
	rmdir("functions/mass_storage.0");
	rmdir("configs/c.1");
	chdir("/");
	rmdir(GADGET);
	if (!WAIT(5000, access(GADGET, F_OK) && access(PC, F_OK)))
		check("USBの機器を片付けられる", false);
}

/* keyだけを押している状態にする。0なら何も押していない。 */
static bool type(int hidg, char key)
{
	return write(hidg, (char[8]){ 0, 0, key }, 8) == 8;
}

static bool refused(int hidg, char key)
{
	return !type(hidg, key) && errno == EAGAIN;
}

static bool writable(int hidg, int ms)
{
	struct pollfd p = { .fd = hidg, .events = POLLOUT };

	return poll(&p, 1, ms) == 1 && p.revents & POLLOUT;
}

/* 書けると言われるたびに書く。空振りが続けば諦める。 */
static bool type_when_told(int hidg, char key)
{
	for (int i = 0; i < 5; i++)
		if (writable(hidg, 1000) && type(hidg, key))
			return true;
	return false;
}

/* 書けるまで眠る書き手。最後にキーを離す。 */
static pid_t typist(const char *device, char first, char last)
{
	pid_t pid = fork();

	if (!pid) {
		int hidg = open(device, O_WRONLY);

		while (first <= last && type(hidg, first))
			first++;
		_exit(first <= last || !type(hidg, 0));
	}
	return pid;
}

static bool finished(pid_t pid, int ms)
{
	int status = -1;

	return WAIT(ms, waitpid(pid, &status, WNOHANG) == pid) && !status;
}

/* --- PCの側 ---------------------------------------------------------------- */

static bool asleep(void)
{
	return is(PC "/power/runtime_status", "suspended") &&
	       is("/sys/class/udc/dummy_udc.0/device/gadget.0/suspended", "1");
}

/* PCを起こし、次のsleeps()まで起こしておく。 */
static void wake(void)
{
	put(PC "/power/control", "on");
}

/* 前の試しが失敗していても、起きているところから眠らせる。 */
static bool sleeps(void)
{
	wake();
	put(PC "/power/control", "auto");
	return WAIT(5000, asleep());
}

static bool woken(void)
{
	bool ok = WAIT(1000, !asleep());

	wake();
	return ok;
}

/*
 * PCが起きているときに書き始め、カーネルがレポートを写している途中でPCを眠らせる。写すページが
 * 眠るまで現れないので、カーネルはそこで待つ。断られたか
 */
static bool refused_halfway(int hidg)
{
	struct uffdio_register page = { .range.len = 4096, .mode = UFFDIO_REGISTER_MODE_MISSING };
	struct uffdio_api api = { .api = UFFD_API };
	struct uffdio_zeropage zero = { 0 };
	int faults = syscall(SYS_userfaultfd, 0);
	struct uffd_msg fault;
	bool ok;
	pid_t pid;

	page.range.start = (long)mmap(NULL, page.range.len, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	zero.range = page.range;
	if (ioctl(faults, UFFDIO_API, &api) || ioctl(faults, UFFDIO_REGISTER, &page))
		return false;
	pid = fork();
	if (!pid) {
		read(faults, &fault, sizeof(fault));
		ok = sleeps();
		_exit(ioctl(faults, UFFDIO_ZEROPAGE, &zero) || !ok);
	}
	ok = write(hidg, (void *)page.range.start, 8) < 0 && errno == EAGAIN;
	close(faults);
	return finished(pid, 1000) && ok;
}

/*
 * 1台目は、開いている間ずっとLinuxが読む。PCがKVMに起こすことを許すのも、その間だけ。
 * キーが押されていると、PCは眠らない。
 */
static int open_keys(void)
{
	char path[64];
	int keys;

	snprintf(path, sizeof(path), "/dev/input/%s",
		 basename(find(PC ":1.0/0003:*/input/input*/event*")));
	WAIT(1000, (keys = open(path, O_RDONLY)) >= 0);
	usleep(100000); /* 開いてから50msの間に来たものは、Linuxが捨てる */
	return keys;
}

/* 次に押されたのがkeyか。0なら、押していたキーが離されたか */
static bool arrives(int keys, char key)
{
	struct pollfd p = { .fd = keys, .events = POLLIN };
	struct input_event event;
	int last = 0;

	while (poll(&p, 1, 1000) == 1 && read(keys, &event, sizeof(event)) == sizeof(event)) {
		if (event.type == EV_MSC)
			last = event.value & 0xff;
		if (event.type == EV_KEY && event.value == !!key)
			return !key || last == key;
	}
	return false;
}

/* 2台目は、Linuxから外しておき、この試験が頼んだときだけ読む。開いている間は、PCは眠らない。 */
static int request(unsigned long type, void *argument)
{
	int fd, result, interface = 1;
	char path[64];

	snprintf(path, sizeof(path), "/dev/bus/usb/001/%03d", atoi(get(PC "/devnum")));
	fd = open(path, O_RDWR);
	result = ioctl(fd, USBDEVFS_CLAIMINTERFACE, &interface);
	if (!result)
		result = ioctl(fd, type, argument);
	close(fd);
	return result;
}

/* 届いた長さ。何も来なければ-1 */
static int fetch(char *report, int ms)
{
	struct usbdevfs_bulktransfer in = { .len = 8, .timeout = ms, .data = report };

	in.ep = strtol(strrchr(find(PC ":1.1/ep_8*"), '_') + 1, NULL, 16);
	return request(USBDEVFS_BULK, &in);
}

static bool fetches(char key)
{
	char report[8];

	return fetch(report, 1000) == 8 && report[2] == key;
}

static int control(int type, int number, int value, int length)
{
	char reply[256];
	struct usbdevfs_ctrltransfer in = { type, number, value, 1, length, 1000, reply };

	return request(USBDEVFS_CONTROL, &in);
}

/* --- 試すこと -------------------------------------------------------------- */

static void test_wakeup(void)
{
	int keys, first, second;
	char report[8], number[8];
	bool ok = true;
	pid_t pid;

	plug_keyboards("1");
	keys = open_keys();
	first = open("/dev/hidg0", O_WRONLY | O_NONBLOCK);
	for (char key = 4; key <= 100; key++)
		ok = ok && WAIT(1000, type(first, key)) && arrives(keys, key);
	check("起きているPCには、書いた順に届く", ok && WAIT(1000, type(first, 0)) && arrives(keys, 0));

	check("眠ったPCは、書かなければ眠ったまま", sleeps() && !WAIT(3000, !asleep()));
	check("眠ったPCは、書くと起きる", writable(first, 0) && refused(first, 4) && woken());
	check("眠っている間に断られたものは届かず、書き直せば届く",
	      WAIT(1000, type(first, 5)) && arrives(keys, 5) &&
	      WAIT(1000, type(first, 0)) && arrives(keys, 0));

	check("渡そうとする間にPCが眠ると、渡さずに断って、PCを起こす", refused_halfway(first) && woken());

	check("動き続けるマウスのように書き続けても、PCは起き、届く",
	      sleeps() && WAIT(1000, type(first, 6)) && arrives(keys, 6) &&
	      WAIT(1000, type(first, 0)) && arrives(keys, 0));
	check("poll()で書けると言われるたびに書いても、PCは起き、届く",
	      sleeps() && type_when_told(first, 7) && arrives(keys, 7) &&
	      type_when_told(first, 0) && arrives(keys, 0));
	strcpy(number, get(PC "/devnum"));
	ok = sleeps() && refused(first, 0);
	pid = fork();
	if (!pid)
		_exit(WAIT(1000, !type(first, 0) && errno != EAGAIN));
	wake();
	check("PCが自分で起きるときに書き続けても、USBの機器は外れない",
	      finished(pid, 2000) && ok && is(PC "/devnum", number));

	ok = sleeps();
	pid = typist("/dev/hidg0", 4, 9);
	for (char key = 4; key <= 9; key++)
		ok = ok && arrives(keys, key);
	check("待つ書き手もPCを起こし、起きてから順に届く",
	      ok && arrives(keys, 0) && finished(pid, 1000));

	put("/sys/bus/usb/drivers/usbhid/unbind", "1-1:1.1");
	second = open("/dev/hidg1", O_WRONLY | O_NONBLOCK);
	check("PCが読まない間は、次を書けない",
	      type(second, 4) && refused(second, 5) && !writable(second, 0));
	pid = fork();
	if (!pid)
		_exit(!writable(second, 9000));
	check("書けるのを待っていたものに、PCが眠ると、起こせることを知らせる",
	      sleeps() && finished(pid, 500));
	check("読まれないものが残っていても、書くとPCは起きる",
	      writable(second, 0) && refused(second, 5) && woken());
	check("残っていたものも次のものも1度ずつ届き、間に空のパケットはない",
	      fetches(4) && WAIT(1000, type(second, 5)) && fetches(5) && fetch(report, 300) < 0);

	close(keys);
	check("PCが許していなければ、書いても起きない",
	      sleeps() && !writable(second, 0) && refused(second, 6) && !WAIT(500, !asleep()));
	pid = typist("/dev/hidg1", 7, 7);
	ok = !finished(pid, 500) && asleep();
	wake();
	check("そのとき、待つ書き手のものはPCが自分で起きてから届く",
	      ok && fetches(7) && fetches(0) && finished(pid, 1000));

	ok = sleeps();
	pid = typist("/dev/hidg1", 8, 8);
	usleep(100000);
	unplug();
	check("眠っている間に取り外しても、書き手は終われる",
	      ok && !type(second, 9) && errno == ESHUTDOWN && !writable(second, 0) &&
	      !kill(pid, SIGKILL) && waitpid(pid, NULL, 0) == pid);
	close(second);
	close(first);

	plug_keyboards("1");
	first = open("/dev/hidg0", O_WRONLY | O_NONBLOCK);
	keys = open_keys();
	ok = sleeps();
	put(PC_PORT, "1");
	close(keys);
	ok = ok && WAIT(5000, access(PC, F_OK)) && !type(first, 4);
	put(PC_PORT, "0");
	keys = open_keys();
	check("眠ったまま電源を切って入れ直したPCにも届く",
	      ok && WAIT(1000, type(first, 5)) && arrives(keys, 5));
	close(keys);
	close(first);
	unplug();
	check("眠っている間は、コントローラーに何も渡していない", !logged("queued while suspended"));
}

static void test_plain_keyboard(void)
{
	int keys, first;
	long start;

	plug_keyboards("0");
	first = open("/dev/hidg0", O_WRONLY | O_NONBLOCK);
	keys = open_keys();
	check("wakeup_on_writeが0なら起こさず、PCが起きてから届く",
	      sleeps() && type(first, 4) && !WAIT(500, !asleep()) &&
	      logged("queued while suspended") && (wake(), arrives(keys, 4)));
	close(keys);
	close(first);

	put("/sys/bus/usb/drivers/usbhid/unbind", "1-1:1.1");
	start = now();
	check("GET_REPORTにすぐ答える", control(0xa1, 1, 0x100, 8) == 8 && now() - start < 500);
	check("64バイトの記述子を、長めに頼むWindowsにも、ちょうど頼むLinuxにも渡せる",
	      control(0x81, 6, 0x2200, 128) == 64 && control(0x81, 6, 0x2200, 64) == 64);
	unplug();
}

static void test_drive(void)
{
	static char image[1 << 20];
	const char *model = "/sys/class/scsi_device/*/device/model";

	put_bytes("/image", image, sizeof(image));
	plug_drive("0");
	check("ディスクの名前", is(find(model), "Disk "));
	unplug();
	plug_drive("1");
	check("CD-ROMの名前", is(find(model), "CD-ROM "));
	put(DRIVE "inquiry_string_cdrom", "\n");
	put(PC_PORT, "1");
	WAIT(5000, access(PC, F_OK));
	put(PC_PORT, "0");
	check("CD-ROMの名前が空なら、ディスクの名前", is(find(model), "Disk "));
	unplug();
}

int main(void)
{
	setbuf(stdout, NULL);
	mount("dev", "/dev", "devtmpfs", 0, NULL);
	mount("proc", "/proc", "proc", 0, NULL);
	mount("sys", "/sys", "sysfs", 0, NULL);
	mount("config", "/config", "configfs", 0, NULL);

	test_wakeup();
	test_plain_keyboard();
	test_drive();
	check("カーネルが警告を出していない", !logged("WARNING:") && !logged("BUG:"));

	printf(failed ? "FAILED: %d\n" : "PASSED\n", failed);
	reboot(RB_POWER_OFF);
}
