#include <ctype.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include <mgba/core/config.h>
#include <mgba/core/core.h>
#include <mgba/core/interface.h>
#include <mgba/core/log.h>
#include <mgba/gba/interface.h>
#include <mgba/internal/gba/input.h>

#define DEFAULT_ROM_PATH "dbz.gba"
#define MAX_READS 256
#define MAX_KEY_EVENTS 256

struct KeyEvent {
    int start_frame;
    int end_frame;
    uint32_t mask;
};

struct ReadReq {
    uint32_t addr;
    int width; /* 8, 16, or 32 */
};

static void silent_log(struct mLogger* logger, int category, enum mLogLevel level, const char* format, va_list args) {
    (void)logger;
    (void)category;
    (void)level;
    (void)format;
    (void)args;
}

static uint32_t parse_single_key(const char* name) {
    if (strcasecmp(name, "A") == 0) return 1u << GBA_KEY_A;
    if (strcasecmp(name, "B") == 0) return 1u << GBA_KEY_B;
    if (strcasecmp(name, "SELECT") == 0 || strcasecmp(name, "SEL") == 0) return 1u << GBA_KEY_SELECT;
    if (strcasecmp(name, "START") == 0) return 1u << GBA_KEY_START;
    if (strcasecmp(name, "RIGHT") == 0) return 1u << GBA_KEY_RIGHT;
    if (strcasecmp(name, "LEFT") == 0) return 1u << GBA_KEY_LEFT;
    if (strcasecmp(name, "UP") == 0) return 1u << GBA_KEY_UP;
    if (strcasecmp(name, "DOWN") == 0) return 1u << GBA_KEY_DOWN;
    if (strcasecmp(name, "R") == 0) return 1u << GBA_KEY_R;
    if (strcasecmp(name, "L") == 0) return 1u << GBA_KEY_L;
    return 0;
}

static bool parse_key_spec(const char* spec, struct KeyEvent* events, int* count) {
    char* copy = strdup(spec);
    if (!copy) return false;

    char* saveptr = NULL;
    char* tok = strtok_r(copy, ",", &saveptr);
    while (tok) {
        if (*count >= MAX_KEY_EVENTS) {
            fprintf(stderr, "Error: too many key events (max %d)\n", MAX_KEY_EVENTS);
            free(copy);
            return false;
        }
        char* colon = strchr(tok, ':');
        if (!colon) {
            fprintf(stderr, "Error: invalid key event '%s' (expected START-END:KEYS or FRAME:KEYS)\n", tok);
            free(copy);
            return false;
        }
        *colon = '\0';
        const char* range_str = tok;
        char* keys_str = colon + 1;

        int f_start = 0, f_end = 0;
        char* dash = strchr(range_str, '-');
        if (dash) {
            f_start = atoi(range_str);
            f_end = atoi(dash + 1);
        } else {
            f_start = atoi(range_str);
            f_end = f_start;
        }
        if (f_end < f_start) {
            int tmp = f_start;
            f_start = f_end;
            f_end = tmp;
        }

        uint32_t mask = 0;
        char* ksave = NULL;
        char* ktok = strtok_r(keys_str, "+", &ksave);
        while (ktok) {
            uint32_t bit = parse_single_key(ktok);
            if (!bit) {
                fprintf(stderr, "Error: unknown GBA key '%s'\n", ktok);
                free(copy);
                return false;
            }
            mask |= bit;
            ktok = strtok_r(NULL, "+", &ksave);
        }

        events[*count].start_frame = f_start;
        events[*count].end_frame = f_end;
        events[*count].mask = mask;
        (*count)++;

        tok = strtok_r(NULL, ",", &saveptr);
    }

    free(copy);
    return true;
}

static void oam_dimensions(uint16_t shape, uint16_t size, int* w, int* h) {
    static const int widths[3][4] = {
        {8, 16, 32, 64},
        {16, 32, 32, 64},
        {8, 8, 16, 32},
    };
    static const int heights[3][4] = {
        {8, 16, 32, 64},
        {8, 8, 16, 32},
        {16, 32, 32, 64},
    };
    if (shape < 3 && size < 4) {
        *w = widths[shape][size];
        *h = heights[shape][size];
    } else {
        *w = 0;
        *h = 0;
    }
}

static void dump_oam(struct mCore* core) {
    uint16_t dispcnt = (uint16_t)core->busRead16(core, 0x04000000u);
    bool obj_enabled = (dispcnt & 0x1000u) != 0;
    int active = 0;
    struct {
        int idx;
        int x, y, w, h;
        uint16_t tile, prio, pal, obj_mode;
        uint16_t attr0, attr1, attr2;
    } entries[128];

    for (int i = 0; i < 128; i++) {
        uint32_t base = 0x07000000u + (uint32_t)(i * 8);
        uint16_t attr0 = (uint16_t)core->busRead16(core, base);
        uint16_t attr1 = (uint16_t)core->busRead16(core, base + 2);
        uint16_t attr2 = (uint16_t)core->busRead16(core, base + 4);

        if (attr0 == 0 && attr1 == 0 && attr2 == 0) {
            continue; /* Uninitialized / zeroed slot */
        }

        uint16_t obj_mode = (attr0 >> 8) & 0x3u;
        if (obj_mode == 2) {
            continue; /* Disabled / hidden */
        }

        uint16_t shape = (attr0 >> 14) & 0x3u;
        uint16_t size = (attr1 >> 14) & 0x3u;
        int w = 0, h = 0;
        oam_dimensions(shape, size, &w, &h);
        if (w == 0 || h == 0) {
            continue;
        }

        int bbox_w = (obj_mode == 3) ? (w * 2) : w;
        int bbox_h = (obj_mode == 3) ? (h * 2) : h;

        int y = (int)(attr0 & 0xFFu);
        if (y >= 160) y -= 256;
        int x = (int)(attr1 & 0x1FFu);
        if (x >= 240) x -= 512;

        if (y >= 160 || (y + bbox_h) <= 0 || x >= 240 || (x + bbox_w) <= 0) {
            continue; /* Off-screen */
        }

        entries[active].idx = i;
        entries[active].x = x;
        entries[active].y = y;
        entries[active].w = w;
        entries[active].h = h;
        entries[active].tile = attr2 & 0x3FFu;
        entries[active].prio = (attr2 >> 10) & 0x3u;
        entries[active].pal = (attr2 >> 12) & 0xFu;
        entries[active].obj_mode = obj_mode;
        entries[active].attr0 = attr0;
        entries[active].attr1 = attr1;
        entries[active].attr2 = attr2;
        active++;
    }

    printf("OAM active: %d / 128 (DISPCNT=0x%04X, OBJ=%s)\n", active, dispcnt, obj_enabled ? "ON" : "OFF");
    for (int i = 0; i < active; i++) {
        printf("  OAM[%3d]: pos=(%4d,%4d) size=%2dx%-2d tile=0x%03X prio=%u pal=%2u mode=%u (0x%04X 0x%04X 0x%04X)\n",
               entries[i].idx,
               entries[i].x,
               entries[i].y,
               entries[i].w,
               entries[i].h,
               entries[i].tile,
               entries[i].prio,
               entries[i].pal,
               entries[i].obj_mode,
               entries[i].attr0,
               entries[i].attr1,
               entries[i].attr2);
    }
}

static bool dump_ppm(const char* path, const color_t* buf, unsigned width, unsigned height) {
    FILE* f = fopen(path, "wb");
    if (!f) {
        fprintf(stderr, "Error: failed to open '%s' for writing\n", path);
        return false;
    }
    fprintf(f, "P6\n%u %u\n255\n", width, height);
    size_t npixels = (size_t)width * (size_t)height;
    uint8_t* rgb = malloc(npixels * 3);
    if (!rgb) {
        fclose(f);
        return false;
    }
    for (size_t i = 0; i < npixels; i++) {
        color_t c = buf[i];
#ifdef COLOR_16_BIT
        rgb[i * 3 + 0] = (uint8_t)M_R8(c);
        rgb[i * 3 + 1] = (uint8_t)M_G8(c);
        rgb[i * 3 + 2] = (uint8_t)M_B8(c);
#else
        rgb[i * 3 + 0] = (uint8_t)(c & 0xFFu);
        rgb[i * 3 + 1] = (uint8_t)((c >> 8) & 0xFFu);
        rgb[i * 3 + 2] = (uint8_t)((c >> 16) & 0xFFu);
#endif
    }
    bool ok = (fwrite(rgb, 1, npixels * 3, f) == npixels * 3);
    free(rgb);
    fclose(f);
    return ok;
}

static void print_usage(const char* prog) {
    fprintf(stderr,
            "Usage: %s [options]\n"
            "  --rom <path>          GBA ROM path (default: %s)\n"
            "  --save <path.eep>     Optional save file (loaded read-only in RAM)\n"
            "  --frames <N>          Number of frames to step headlessly (default: 120)\n"
            "  --keys <spec>         Frame-range keys, e.g. 60-65:START,90-95:A+RIGHT\n"
            "  --read32 <hex_addr>   Read 32-bit word after stepping (repeatable)\n"
            "  --read16 <hex_addr>   Read 16-bit halfword after stepping (repeatable)\n"
            "  --read8 <hex_addr>    Read 8-bit byte after stepping (repeatable)\n"
            "  --dump-oam            Dump active on-screen OAM sprites from 0x07000000\n"
            "  --dump-ppm <out.ppm>  Dump 240x160 raw P6 PPM framebuffer\n",
            prog, DEFAULT_ROM_PATH);
}

static double now_sec(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

int main(int argc, char** argv) {
    const char* rom_path = DEFAULT_ROM_PATH;
    const char* save_path = NULL;
    const char* ppm_path = NULL;
    int frames = 120;
    bool want_oam = false;

    struct KeyEvent key_events[MAX_KEY_EVENTS];
    int key_event_count = 0;

    struct ReadReq reads[MAX_READS];
    int read_count = 0;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--rom") == 0 && i + 1 < argc) {
            rom_path = argv[++i];
        } else if (strcmp(argv[i], "--save") == 0 && i + 1 < argc) {
            save_path = argv[++i];
        } else if (strcmp(argv[i], "--frames") == 0 && i + 1 < argc) {
            frames = atoi(argv[++i]);
        } else if (strcmp(argv[i], "--keys") == 0 && i + 1 < argc) {
            if (!parse_key_spec(argv[++i], key_events, &key_event_count)) {
                return 2;
            }
        } else if (strcmp(argv[i], "--read32") == 0 && i + 1 < argc) {
            if (read_count < MAX_READS) {
                reads[read_count].addr = (uint32_t)strtoul(argv[++i], NULL, 0);
                reads[read_count].width = 32;
                read_count++;
            } else {
                i++;
            }
        } else if (strcmp(argv[i], "--read16") == 0 && i + 1 < argc) {
            if (read_count < MAX_READS) {
                reads[read_count].addr = (uint32_t)strtoul(argv[++i], NULL, 0);
                reads[read_count].width = 16;
                read_count++;
            } else {
                i++;
            }
        } else if (strcmp(argv[i], "--read8") == 0 && i + 1 < argc) {
            if (read_count < MAX_READS) {
                reads[read_count].addr = (uint32_t)strtoul(argv[++i], NULL, 0);
                reads[read_count].width = 8;
                read_count++;
            } else {
                i++;
            }
        } else if (strcmp(argv[i], "--dump-oam") == 0) {
            want_oam = true;
        } else if (strcmp(argv[i], "--dump-ppm") == 0 && i + 1 < argc) {
            ppm_path = argv[++i];
        } else if (strcmp(argv[i], "--help") == 0 || strcmp(argv[i], "-h") == 0) {
            print_usage(argv[0]);
            return 0;
        } else {
            fprintf(stderr, "Error: unknown argument '%s'\n", argv[i]);
            print_usage(argv[0]);
            return 2;
        }
    }

    struct mLogger logger = { .log = silent_log, .filter = NULL };
    mLogSetDefaultLogger(&logger);

    struct mCore* core = mCoreFind(rom_path);
    if (!core) {
        fprintf(stderr, "Error: mCoreFind failed for '%s'\n", rom_path);
        return 1;
    }

    core->init(core);
    mCoreInitConfig(core, NULL);
    mCoreConfigSetDefaultIntValue(&core->config, "skipBios", 1);
    mCoreConfigSetDefaultIntValue(&core->config, "useBios", 0);
    mCoreLoadConfig(core);

    if (!mCoreLoadFile(core, rom_path)) {
        fprintf(stderr, "Error: mCoreLoadFile failed for '%s'\n", rom_path);
        mCoreConfigDeinit(&core->config);
        core->deinit(core);
        return 1;
    }

    if (save_path) {
        if (!mCoreLoadSaveFile(core, save_path, true)) {
            fprintf(stderr, "Error: mCoreLoadSaveFile failed for '%s'\n", save_path);
            mCoreConfigDeinit(&core->config);
            core->deinit(core);
            return 1;
        }
    }

    unsigned width = GBA_VIDEO_HORIZONTAL_PIXELS;
    unsigned height = GBA_VIDEO_VERTICAL_PIXELS;
    core->desiredVideoDimensions(core, &width, &height);

    color_t* video_buf = calloc((size_t)width * (size_t)height, sizeof(color_t));
    if (!video_buf) {
        fprintf(stderr, "Error: failed to allocate video buffer\n");
        mCoreConfigDeinit(&core->config);
        core->deinit(core);
        return 1;
    }

    core->setVideoBuffer(core, video_buf, width);
    core->reset(core);

    double t0 = now_sec();
    for (int f = 0; f < frames; f++) {
        uint32_t keys = 0;
        for (int k = 0; k < key_event_count; k++) {
            if (f >= key_events[k].start_frame && f <= key_events[k].end_frame) {
                keys |= key_events[k].mask;
            }
        }
        core->setKeys(core, keys);
        core->runFrame(core);
    }
    double elapsed = now_sec() - t0;

    for (int i = 0; i < read_count; i++) {
        uint32_t addr = reads[i].addr;
        if (reads[i].width == 32) {
            uint32_t val = core->busRead32(core, addr);
            printf("0x%08X = 0x%08X\n", addr, val);
        } else if (reads[i].width == 16) {
            uint32_t val = core->busRead16(core, addr) & 0xFFFFu;
            printf("0x%08X = 0x%04X\n", addr, val);
        } else {
            uint32_t val = core->busRead8(core, addr) & 0xFFu;
            printf("0x%08X = 0x%02X\n", addr, val);
        }
    }

    if (want_oam) {
        dump_oam(core);
    }

    if (ppm_path) {
        if (dump_ppm(ppm_path, video_buf, width, height)) {
            printf("PPM written: %s (%ux%u)\n", ppm_path, width, height);
        } else {
            free(video_buf);
            mCoreConfigDeinit(&core->config);
            core->deinit(core);
            return 1;
        }
    }

    double fps = (elapsed > 0.0) ? ((double)frames / elapsed) : 0.0;
    printf("Stepped %d frames in %.2f ms (%.1f FPS)\n", frames, elapsed * 1000.0, fps);

    free(video_buf);
    mCoreConfigDeinit(&core->config);
    core->deinit(core);
    return 0;
}
