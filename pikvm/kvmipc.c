// SPDX-License-Identifier: GPL-3.0-or-later
#include "kvmipc.h"

#include <unistd.h>

#include <sys/socket.h>
#include <sys/time.h>
#include <sys/un.h>

#include "../libs/types.h"
#include "../libs/tools.h"
#include "../libs/logging.h"
#include "../libs/frame.h"


typedef struct {
	u32	size;
	u32	kind;
	u16	width;
	u16	height;
} _header_s;

_Static_assert(sizeof(_header_s) == 12, "Wrong header size");

#define _KIND_KEY	1 // 0は前のフレームが要るもの、2からは映像がないとき
#define _MAX_SIZE	((u32)32 * 1024 * 1024)


static int _receive(int fd, void *data, uz size);


int us_kvmipc_connect(const char *path, uint codec) {
	struct sockaddr_un addr = {.sun_family = AF_UNIX};
	US_SNPRINTF(addr.sun_path, sizeof(addr.sun_path), "%s", path);
	const struct timeval timeout = {.tv_sec = 3};

	int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
	if (
		fd < 0
		|| setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) < 0
		|| setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) < 0
		|| connect(fd, (const struct sockaddr*)&addr, sizeof(addr)) < 0
	) {
		US_LOG_VERBOSE_PERROR("KVM-IPC: Can't connect to %s", path);
		US_CLOSE_FD(fd);
		return -1;
	}
	us_kvmipc_command(fd, US_KVMIPC_CODEC, codec);
	return fd;
}

// 失敗したことは、次のus_kvmipc_read()で分かる
void us_kvmipc_command(int fd, uint name, uint value) {
	const u8 command[4] = {name, 0, value & 0xFF, value >> 8};
	send(fd, command, sizeof(command), MSG_NOSIGNAL);
}

// 次のフレームを頼んで待つ。届けば1、映像がなければ0、つなぎ直しが要れば-1を返す
int us_kvmipc_read(int fd, us_frame_s *frame) {
	us_kvmipc_command(fd, US_KVMIPC_NEXT, 0);

	_header_s header;
	if (_receive(fd, &header, sizeof(header)) < 0) {
		return -1;
	}
	if (header.size > _MAX_SIZE) {
		US_LOG_ERROR("KVM-IPC: Invalid header");
		return -1;
	}
	us_frame_realloc_data(frame, header.size);
	if (_receive(fd, frame->data, header.size) < 0) {
		return -1;
	}
	if (header.kind > _KIND_KEY) {
		return 0; // 理由は、映像プログラムのログにある
	}

	frame->used = header.size;
	frame->width = header.width;
	frame->height = header.height;
	frame->key = (header.kind == _KIND_KEY);
	const ldf now_ts = us_get_now_monotonic();
	frame->grab_begin_ts = now_ts;
	frame->grab_end_ts = now_ts;
	frame->encode_begin_ts = now_ts;
	frame->encode_end_ts = now_ts;
	return 1;
}

static int _receive(int fd, void *data, uz size) {
	// 0バイトでも、recv()は次に何か届くまで待つ
	return (size == 0 || recv(fd, data, size, MSG_WAITALL) == (sz)size ? 0 : -1);
}
