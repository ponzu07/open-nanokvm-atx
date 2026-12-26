// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "../libs/types.h"
#include "../libs/frame.h"

// 映像プログラムから、符号化の済んだフレームを受け取る。取り決めはcrates/common/src/video.rsにある。
// ustreamerのsrc/ustreamer/に置く。

// コマンドの種類
#define US_KVMIPC_CODEC		0
#define US_KVMIPC_NEXT		1
#define US_KVMIPC_KEY		2
#define US_KVMIPC_BITRATE	3
#define US_KVMIPC_QUALITY	4
#define US_KVMIPC_FPS		5
#define US_KVMIPC_GOP		6

// US_KVMIPC_CODECの値
#define US_KVMIPC_JPEG		0
#define US_KVMIPC_H264		1

int us_kvmipc_connect(const char *path, uint codec);
void us_kvmipc_command(int fd, uint name, uint value);
int us_kvmipc_read(int fd, us_frame_s *frame);
