// サーバーがリンクするlibkvmの代わり。HDMIの代わりにイメージの中の動く絵を、音の代わりに440Hzを渡す。
// サーバーが決めた設定は、/run/below/videoに1行ずつ書く。
// /run/below/no-signalがある間は、HDMIがつながっていないことにする。
#include <math.h>
#include <opus/opus.h>
#include <time.h>

#include "../../server/include/kvm_vision.h"

#define PICTURES 120  // 1.jpgから120.jpgまで
#define GROUP 30      // キーフレームは30枚ごと

struct picture {
    uint8_t data[1 << 20];
    uint32_t size;
};
static struct picture jpeg[PICTURES], h264[PICTURES], h265[PICTURES];
static FILE* settings;
static int next, fps, is_key_wanted;

static void load(struct picture* pictures, const char* kind) {
    for (int i = 0; i < PICTURES; i++) {
        char name[64];
        snprintf(name, sizeof name, "/usr/share/pictures/%d.%s", i + 1, kind);
        FILE* file = fopen(name, "rb");
        if (!file) {
            perror(name);
            exit(1);
        }
        pictures[i].size = fread(pictures[i].data, 1, sizeof pictures[i].data, file);
        fclose(file);
    }
}

// 前に呼ばれてからperiod秒がたつまで待つ
static void wait_for(struct timespec* last, double period) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    double left = period - (now.tv_sec - last->tv_sec) - (now.tv_nsec - last->tv_nsec) / 1e9;
    if (left > 0) usleep(left * 1e6);
    clock_gettime(CLOCK_MONOTONIC, last);
}

static int set(const char* name, int value) {
    fprintf(settings, "%s %d\n", name, value);
    return 0;
}

void kvmv_init(uint8_t debug) {
    load(jpeg, "jpg");
    load(h264, "h264");
    load(h265, "h265");
    settings = fopen("/run/below/video", "a");
    setlinebuf(settings);
}

int kvmv_read_img(uint16_t width, uint16_t height, uint8_t type, uint16_t quality,
                  uint8_t** data, uint32_t* size) {
    static struct timespec last;
    wait_for(&last, 1.0 / (fps ? fps : 30));
    if (access("/run/below/no-signal", F_OK) == 0) return IMG_NOT_EXIST;

    if (is_key_wanted) next = (next / GROUP + 1) * GROUP;
    is_key_wanted = 0;
    int i = next++ % PICTURES;
    struct picture* picture = type == IMG_MJPEG_TYPE ? &jpeg[i] : type == IMG_H264_TYPE_SPS ? &h264[i] : &h265[i];
    *data = picture->data;
    *size = picture->size;
    if (type == IMG_MJPEG_TYPE) return type;
    int key = type == IMG_H264_TYPE_SPS ? IMG_H264_TYPE_IF : IMG_H265_TYPE_IF;
    return i % GROUP ? key + 1 : key;
}

int kvmv_read_audio(uint8_t** data, uint32_t* size) {
    static OpusEncoder* encoder;
    static struct timespec last;
    static uint8_t packet[1500];
    static int time;
    int16_t samples[960 * 2];
    if (!encoder) encoder = opus_encoder_create(48000, 2, OPUS_APPLICATION_AUDIO, NULL);
    for (int i = 0; i < 960; i++, time++)
        samples[2 * i] = samples[2 * i + 1] = 8000 * sin(2 * M_PI * 440 * (time % 48000) / 48000);
    wait_for(&last, 0.02);
    *data = packet;
    *size = opus_encode(encoder, samples, 960, packet, sizeof packet);
    return 0;
}

int kvmv_request_idr(void) { return is_key_wanted = 1, 0; }
int kvmv_set_fps(uint8_t value) { return set("fps", fps = value); }
int kvmv_get_fps(void) { return fps; }
int kvmv_set_gop(uint8_t value) { return set("gop", value); }
int kvmv_set_gop_ex(uint32_t value) { return set("gop", value); }
int kvmv_set_bitrate(uint16_t value) { return set("bitrate", value); }
int kvmv_set_mjpeg_quality(uint16_t value) { return set("quality", value); }
int kvmv_set_rate_control(uint8_t value) { return set("vbr", value); }
int kvmv_hdmi_control(uint8_t value) { return set("hdmi", value); }
int kvmv_get_sps_frame(uint8_t** data, uint32_t* size) { return IMG_NOT_EXIST; }
int kvmv_get_pps_frame(uint8_t** data, uint32_t* size) { return IMG_NOT_EXIST; }
int kvmv_free_data(uint8_t** data) { return 0; }
void kvmv_close_video_stream(void) {}
void kvmv_free_all_data(void) {}
void kvmv_deinit(void) {}
