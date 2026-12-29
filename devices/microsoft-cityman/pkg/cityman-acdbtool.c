// SPDX-License-Identifier: Apache-2.0
/*
 * acdbtool: read Qualcomm audio calibration databases (.acdb) and build the
 * payloads the ADSP takes, without the proprietary loader.
 *
 * File format (decoded from the files themselves):
 *   "QCMSNDDB", 8 bytes, then a container: 8-byte tag ("AVDB" device data,
 *   "GCDB" global data), u32 size, u32 size, then chunks: 8-byte tag (NUL
 *   padded), u32 length, data.
 *   For each calibration type XXXX:
 *     XXXXLUT0  u32 rows, rows of u32 keys; the last two columns are byte
 *               offsets into XXXXCDFT and XXXXCDOT
 *     XXXXCDFT  at an offset: u32 n, n x (module id, parameter id)
 *     XXXXCDOT  at an offset: u32 n, n x offset into DATAPOOL
 *   DATAPOOL    entries: u32 size, data
 *   DPROPLUT    device properties: rows (device, property, DATAPOOL offset)
 *   GPROPLUT    global properties: rows (property, DATAPOOL offset)
 */
#include <errno.h>
#include <dirent.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/stat.h>
#include <stdlib.h>
#include <string.h>
#include <sound/asound.h>
#include <sys/ioctl.h>
#include <unistd.h>

#define MAX_FILES	16
#define MAX_CHUNKS	96

/* properties */
#define PROP_COPP_TOPOLOGIES	0x000113ad	/* device: (app type, COPP topology) pairs */
#define PROP_POPP_TOPOLOGIES	0x000113ae	/* global: (app type, stream topology) pairs */
#define PROP_ADM_TOPOLOGY_DEFS	0x00012e47	/* global: custom COPP topology definitions */
#define PROP_ASM_TOPOLOGY_DEFS	0x00012e48	/* global: custom POPP topology definitions */

/* "ADM Calibration" (q6routing) and "ASM Calibration" (q6asm-dai) control blobs */
#define QCAL_MAGIC	0x4c414351

struct chunk {
	char tag[9];
	const uint8_t *data;
	uint32_t len;
};

struct acdb_file {
	char path[1024];
	uint8_t *buf;
	size_t size;
	int nchunks;
	struct chunk chunks[MAX_CHUNKS];
};

static struct acdb_file files[MAX_FILES];
static int nfiles;

static uint32_t rd32(const uint8_t *p)
{
	return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24;
}

static void wr32(uint8_t *p, uint32_t v)
{
	p[0] = v;
	p[1] = v >> 8;
	p[2] = v >> 16;
	p[3] = v >> 24;
}

static int load_file(const char *path)
{
	struct acdb_file *f = &files[nfiles];
	FILE *fp = fopen(path, "rb");
	size_t off;

	if (!fp)
		return -errno;
	fseek(fp, 0, SEEK_END);
	f->size = ftell(fp);
	rewind(fp);
	f->buf = malloc(f->size);
	if (!f->buf || fread(f->buf, 1, f->size, fp) != f->size) {
		fclose(fp);
		free(f->buf);
		return -EIO;
	}
	fclose(fp);
	if (f->size < 32 || memcmp(f->buf, "QCMSNDDB", 8)) {
		free(f->buf);
		return -EINVAL;
	}
	snprintf(f->path, sizeof(f->path), "%s", path);
	for (off = 32; off + 12 <= f->size && f->nchunks < MAX_CHUNKS;) {
		struct chunk *c = &f->chunks[f->nchunks++];
		uint32_t len = rd32(f->buf + off + 8);

		if (off + 12 + len > f->size)
			return -EINVAL;
		memcpy(c->tag, f->buf + off, 8);
		c->tag[8] = 0;
		c->data = f->buf + off + 12;
		c->len = len;
		off += 12 + len;
	}
	nfiles++;
	return 0;
}

static int load_dir(const char *dir)
{
	struct dirent *de;
	DIR *d = opendir(dir);
	char path[600];

	if (!d)
		return -errno;
	while ((de = readdir(d)) && nfiles < MAX_FILES) {
		size_t n = strlen(de->d_name);

		if (n < 5 || strcmp(de->d_name + n - 5, ".acdb"))
			continue;
		snprintf(path, sizeof(path), "%s/%s", dir, de->d_name);
		if (load_file(path))
			fprintf(stderr, "%s: not a calibration database\n", path);
	}
	closedir(d);
	return nfiles ? 0 : -ENOENT;
}

static const struct chunk *find_chunk(const struct acdb_file *f, const char *tag)
{
	for (int i = 0; i < f->nchunks; i++)
		if (!strcmp(f->chunks[i].tag, tag))
			return &f->chunks[i];
	return NULL;
}

/* A DATAPOOL entry: its size, data */
static const uint8_t *pool_entry(const struct acdb_file *f, uint32_t off, uint32_t *size)
{
	const struct chunk *pool = find_chunk(f, "DATAPOOL");

	if (!pool || off + 4 > pool->len)
		return NULL;
	*size = rd32(pool->data + off);
	if (off + 4 + *size > pool->len)
		return NULL;
	return pool->data + off + 4;
}

/* The LUT rows of a table: count, columns per row */
static const uint8_t *lut_rows(const struct acdb_file *f, const char *type, uint32_t *rows, uint32_t *cols)
{
	char tag[9];
	const struct chunk *lut;

	snprintf(tag, sizeof(tag), "%sLUT0", type);
	lut = find_chunk(f, tag);
	if (!lut || lut->len < 4)
		return NULL;
	*rows = rd32(lut->data);
	if (!*rows || (lut->len - 4) % (*rows * 4))
		return NULL;
	*cols = (lut->len - 4) / *rows / 4;
	return lut->data + 4;
}

/* A device or global property: the file holding it, its data */
static const uint8_t *find_prop(int dev, uint32_t prop, uint32_t *size, const struct acdb_file **where)
{
	for (int i = 0; i < nfiles; i++) {
		const struct acdb_file *f = &files[i];
		const struct chunk *lut = find_chunk(f, dev < 0 ? "GPROPLUT" : "DPROPLUT");
		uint32_t n, cols;

		if (!lut || lut->len < 4)
			continue;
		n = rd32(lut->data);
		if (!n)
			continue;
		cols = (lut->len - 4) / n / 4;
		for (uint32_t r = 0; r < n; r++) {
			const uint8_t *row = lut->data + 4 + r * cols * 4;

			if (dev >= 0 && (rd32(row) != (uint32_t)dev || rd32(row + 4) != prop))
				continue;
			if (dev < 0 && rd32(row) != prop)
				continue;
			if (where)
				*where = f;
			return pool_entry(f, rd32(row + (cols - 1) * 4), size);
		}
	}
	return NULL;
}

struct buf {
	uint8_t *data;
	size_t len, cap;
};

static int buf_add(struct buf *b, const void *data, size_t len)
{
	if (b->len + len > b->cap) {
		size_t cap = b->cap ? b->cap * 2 : 4096;

		while (cap < b->len + len)
			cap *= 2;
		b->data = realloc(b->data, cap);
		if (!b->data)
			return -ENOMEM;
		b->cap = cap;
	}
	if (data)
		memcpy(b->data + b->len, data, len);
	else
		memset(b->data + b->len, 0, len);
	b->len += len;
	return 0;
}

/*
 * The parameters of one LUT row, as the ADSP set-parameters payload takes
 * them: module id, parameter id, u16 size, u16 reserved, data (4-aligned).
 */
static int row_params(const struct acdb_file *f, const char *type, const uint8_t *row, uint32_t cols,
		      struct buf *out, int verbose)
{
	char tag[9];
	const struct chunk *cdft, *cdot;
	uint32_t fo = rd32(row + (cols - 2) * 4), oo = rd32(row + (cols - 1) * 4), n;

	/* the voice volume table (VGD2) keeps its parameters in VCD2 */
	if (!strcmp(type, "VGD2"))
		type = "VCD2";

	snprintf(tag, sizeof(tag), "%sCDFT", type);
	cdft = find_chunk(f, tag);
	snprintf(tag, sizeof(tag), "%sCDOT", type);
	cdot = find_chunk(f, tag);
	if (!cdft || !cdot || fo + 4 > cdft->len || oo + 4 > cdot->len)
		return -EINVAL;
	n = rd32(cdft->data + fo);
	if (n != rd32(cdot->data + oo) || fo + 4 + n * 8 > cdft->len || oo + 4 + n * 4 > cdot->len)
		return -EINVAL;
	for (uint32_t i = 0; i < n; i++) {
		uint32_t mid = rd32(cdft->data + fo + 4 + i * 8), pid = rd32(cdft->data + fo + 8 + i * 8);
		uint32_t size;
		const uint8_t *data = pool_entry(f, rd32(cdot->data + oo + 4 + i * 4), &size);
		uint8_t hdr[12];

		if (!data || size > 0xffff)
			return -EINVAL;
		if (verbose)
			printf("  module %#010x param %#010x size %u\n", mid, pid, size);
		wr32(hdr, mid);
		wr32(hdr + 4, pid);
		wr32(hdr + 8, (size + 3) & ~3u);
		if (buf_add(out, hdr, 12) || buf_add(out, data, size) ||
		    buf_add(out, NULL, ((size + 3) & ~3u) - size))
			return -ENOMEM;
	}
	return 0;
}

/* Audio COPP calibration (gain independent) of a device */
static int audproc(int dev, uint32_t rate, uint32_t app, struct buf *out, int verbose)
{
	for (int i = 0; i < nfiles; i++) {
		uint32_t rows, cols;
		const uint8_t *r = lut_rows(&files[i], "ACGI", &rows, &cols);

		for (uint32_t k = 0; r && k < rows; k++, r += cols * 4)
			if (rd32(r) == (uint32_t)dev && rd32(r + 4) == rate && rd32(r + 8) == app)
				return row_params(&files[i], "ACGI", r, cols, out, verbose);
	}
	return -ENOENT;
}

static uint32_t copp_topology(int dev, uint32_t app)
{
	uint32_t size;
	const uint8_t *p = find_prop(dev, PROP_COPP_TOPOLOGIES, &size, NULL);

	for (uint32_t i = 0; p && i + 8 <= size; i += 8)
		if (rd32(p + i) == app)
			return rd32(p + i + 4);
	return 0;
}

/* Audio stream (POPP) calibration of an app type */
static int audstream(uint32_t app, struct buf *out, int verbose)
{
	for (int i = 0; i < nfiles; i++) {
		uint32_t rows, cols;
		const uint8_t *r = lut_rows(&files[i], "ASTM", &rows, &cols);

		for (uint32_t k = 0; r && k < rows; k++, r += cols * 4)
			if (rd32(r) == app)
				return row_params(&files[i], "ASTM", r, cols, out, verbose);
	}
	return -ENOENT;
}

static uint32_t popp_topology(uint32_t app)
{
	uint32_t size;
	const uint8_t *p = find_prop(-1, PROP_POPP_TOPOLOGIES, &size, NULL);

	for (uint32_t i = 0; p && i + 8 <= size; i += 8)
		if (rd32(p + i) == app)
			return rd32(p + i + 4);
	return 0;
}

/*
 * Voice calibration ("Voice Calibration" control of q6voice-dai): a header
 * (magic, TX and RX vocproc topology, section count), then sections (type,
 * size, data padded to 4 bytes). The tables are what the DSP registers: rows
 * of column values, u32 parameter size, then the parameters; the DSP picks
 * the rows of the network and rates of the call itself.
 */
#define QVOC_MAGIC	0x434f5651
#define PROP_VOC_TOPOLOGY	0x000113af	/* device: vocproc topology */

enum {
	QVOC_VOCPROC_COL = 1,
	QVOC_VOCPROC,
	QVOC_DEV_CFG,
	QVOC_VOL_COL,
	QVOC_VOL,
	QVOC_STRM_COL,
	QVOC_STRM,
};

/*
 * The tables' columns, as stock gives them to the DSP: count, then per
 * column its id, type (u32) and default value.
 */
#define VSS_COL_NETWORK		0x00011350
#define VSS_COL_RX_RATE		0x00011351
#define VSS_COL_TX_RATE		0x00011352
#define VSS_COL_VOL_INDEX	0x00011358
#define VSS_COL_TYPE_U32	0x0001135c
#define VSS_NETWORK_NONE	0x0001135e

static const uint32_t col_vocproc[] = {
	3,
	VSS_COL_NETWORK, VSS_COL_TYPE_U32, VSS_NETWORK_NONE,
	VSS_COL_TX_RATE, VSS_COL_TYPE_U32, 0,
	VSS_COL_RX_RATE, VSS_COL_TYPE_U32, 0,
};

static const uint32_t col_vol[] = {
	4,
	VSS_COL_NETWORK, VSS_COL_TYPE_U32, VSS_NETWORK_NONE,
	VSS_COL_TX_RATE, VSS_COL_TYPE_U32, 0,
	VSS_COL_RX_RATE, VSS_COL_TYPE_U32, 0,
	VSS_COL_VOL_INDEX, VSS_COL_TYPE_U32, 0xffffffff,
};

/* device configuration entries stock adds: the ACDB ids of the pair */
#define VSS_MODULE_DEV_ID	0x000130b0
#define VSS_PARAM_TX_DEV_ID	0x000130b5
#define VSS_PARAM_RX_DEV_ID	0x000130b1

static int add_u32s(struct buf *b, const uint32_t *v, size_t n)
{
	uint8_t w[4];

	for (size_t i = 0; i < n; i++) {
		wr32(w, v[i]);
		if (buf_add(b, w, 4))
			return -ENOMEM;
	}
	return 0;
}

/*
 * A table of LUT rows: per row the value columns (after the key columns),
 * the parameter size, the parameters. key NULL takes every row.
 */
static int voc_table(const char *type, const uint32_t *key, uint32_t nkey, uint32_t nval,
		     struct buf *out, unsigned int *count)
{
	*count = 0;
	for (int i = 0; i < nfiles; i++) {
		uint32_t rows, cols;
		const uint8_t *r = lut_rows(&files[i], type, &rows, &cols);

		if (r && cols != nkey + nval + 2)
			return -EINVAL;
		for (uint32_t k = 0; r && k < rows; k++, r += cols * 4) {
			struct buf p = { 0 };
			uint32_t j, v;
			int ret;

			for (j = 0; key && j < nkey; j++)
				if (rd32(r + j * 4) != key[j])
					break;
			if (key && j < nkey)
				continue;
			ret = row_params(&files[i], type, r, cols, &p, 0);
			if (ret) {
				free(p.data);
				return ret;
			}
			for (j = 0; j < nval; j++) {
				v = rd32(r + (nkey + j) * 4);
				if (add_u32s(out, &v, 1))
					return -ENOMEM;
			}
			v = p.len;
			if (add_u32s(out, &v, 1) || buf_add(out, p.data, p.len))
				return -ENOMEM;
			free(p.data);
			(*count)++;
		}
	}
	return 0;
}

static int voc_section(struct buf *b, uint32_t type, const void *data, size_t len, uint32_t *count)
{
	uint32_t h[2] = { type, len };

	if (add_u32s(b, h, 2) || buf_add(b, data, len) || buf_add(b, NULL, ((len + 3) & ~3u) - len))
		return -ENOMEM;
	(*count)++;
	return 0;
}

/* The port rate stock looks the vocproc rows up with: Bluetooth SCO, or 48 kHz */
static uint32_t voc_dev_rate(uint32_t dev)
{
	if (dev == 21 || dev == 22 || dev == 122)
		return 8000;
	if (dev == 38 || dev == 39 || dev == 123)
		return 16000;
	return 48000;
}

static uint32_t voc_topology(uint32_t dev)
{
	uint32_t size;
	const uint8_t *p = find_prop(dev, PROP_VOC_TOPOLOGY, &size, NULL);

	return p && size >= 4 ? rd32(p) : 0;
}

static int voice_cal(uint32_t tx, uint32_t rx, uint32_t feature, struct buf *b)
{
	struct buf t = { 0 };
	uint32_t key[4], count = 0, h[4];
	unsigned int rows;
	int ret;

	buf_add(b, NULL, sizeof(h));

	/* vocproc: rows of the pair at the ports' rates */
	key[0] = tx;
	key[1] = rx;
	key[2] = voc_dev_rate(tx);
	key[3] = voc_dev_rate(rx);
	ret = voc_table("VCGI", key, 4, 3, &t, &rows);
	if (ret)
		return ret;
	printf("vocproc: %u rows, %zu bytes\n", rows, t.len);
	if (rows && (voc_section(b, QVOC_VOCPROC_COL, col_vocproc, sizeof(col_vocproc), &count) ||
		     voc_section(b, QVOC_VOCPROC, t.data, t.len, &count)))
		return -ENOMEM;
	t.len = 0;

	/* device configuration of the pair, then its ACDB ids */
	ret = voc_table("VDPI", key, 2, 0, &t, &rows);
	if (ret)
		return ret;
	if (rows) {
		uint32_t ids[] = { VSS_MODULE_DEV_ID, VSS_PARAM_TX_DEV_ID, 4, tx,
				   VSS_MODULE_DEV_ID, VSS_PARAM_RX_DEV_ID, 4, rx };
		struct buf d = { 0 };

		/* the table form's row size is not part of the configuration */
		if (buf_add(&d, t.data + 4, t.len - 4) || add_u32s(&d, ids, 8) ||
		    voc_section(b, QVOC_DEV_CFG, d.data, d.len, &count))
			return -ENOMEM;
		printf("device configuration: %zu bytes\n", d.len);
		free(d.data);
	}
	t.len = 0;

	/* volume: rows of the pair and feature set, by volume step */
	key[2] = feature;
	ret = voc_table("VGD2", key, 3, 4, &t, &rows);
	if (ret)
		return ret;
	printf("volume: %u rows, %zu bytes\n", rows, t.len);
	if (rows && (voc_section(b, QVOC_VOL_COL, col_vol, sizeof(col_vol), &count) ||
		     voc_section(b, QVOC_VOL, t.data, t.len, &count)))
		return -ENOMEM;
	t.len = 0;

	/* stream: every row (global) */
	ret = voc_table("VSTM", NULL, 0, 3, &t, &rows);
	if (ret)
		return ret;
	printf("stream: %u rows, %zu bytes\n", rows, t.len);
	if (rows && (voc_section(b, QVOC_STRM_COL, col_vocproc, sizeof(col_vocproc), &count) ||
		     voc_section(b, QVOC_STRM, t.data, t.len, &count)))
		return -ENOMEM;
	free(t.data);

	h[0] = QVOC_MAGIC;
	h[1] = voc_topology(tx);
	h[2] = voc_topology(rx);
	h[3] = count;
	for (int i = 0; i < 4; i++)
		wr32(b->data + i * 4, h[i]);
	printf("topologies: TX %#x, RX %#x\n", h[1], h[2]);
	return 0;
}

static int write_file(const char *path, const void *data, size_t len)
{
	FILE *fp = fopen(path, "wb");

	/* readable by the audio group: the call audio service reads the call's */
	if (fp)
		fchmod(fileno(fp), 0640);
	if (!fp || fwrite(data, 1, len, fp) != len) {
		perror(path);
		if (fp)
			fclose(fp);
		return 1;
	}
	return fclose(fp) ? 1 : 0;
}

static void usage(void)
{
	fprintf(stderr,
		"usage: acdbtool DIR devices\n"
		"       acdbtool DIR adm-cal PORT DEV RATE APP OUT [MOD:PARAM=VAL...]\n"
		"                                                     COPP topology + calibration blob,\n"
		"                                                     with 4-byte parameters replaced\n"
		"       acdbtool DIR asm-cal FE APP OUT              stream topology + calibration blob\n"
		"       acdbtool DIR voice-cal TX RX FEATURE OUT     voice topologies + calibration blob\n"
		"       acdbtool DIR adm-topologies OUT              custom COPP topology definitions\n"
		"       acdbtool DIR asm-topologies OUT              custom POPP topology definitions\n");
}

/*
 * Replace a 4-byte parameter ("MOD:PARAM=VALUE") in a list of
 * (module, param, u16 size, u16 0, data) records starting at off.
 */
static int set_param(struct buf *b, size_t off, const char *arg)
{
	char *end;
	uint32_t mod = strtoul(arg, &end, 0), param, val;

	if (*end++ != ':')
		return -EINVAL;
	param = strtoul(end, &end, 0);
	if (*end++ != '=')
		return -EINVAL;
	val = strtoul(end, NULL, 0);

	while (off + 12 <= b->len) {
		uint8_t *r = b->data + off;
		uint32_t size = r[8] | r[9] << 8;

		if (off + 12 + size > b->len)
			break;
		if (rd32(r) == mod && rd32(r + 4) == param && size == 4) {
			wr32(r + 12, val);
			return 0;
		}
		off += 12 + size;
	}

	return -ENOENT;
}

int main(int argc, char **argv)
{
	if (argc < 3) {
		usage();
		return 1;
	}
	if (load_dir(argv[1])) {
		fprintf(stderr, "%s: no calibration databases\n", argv[1]);
		return 1;
	}

	if (!strcmp(argv[2], "devices")) {
		for (int i = 0; i < nfiles; i++) {
			const struct chunk *lut = find_chunk(&files[i], "DPROPLUT");
			uint32_t n = lut && lut->len >= 4 ? rd32(lut->data) : 0, last = ~0u;

			printf("%s:", files[i].path);
			for (uint32_t r = 0; r < n; r++) {
				uint32_t dev = rd32(lut->data + 4 + r * 12);

				if (dev != last)
					printf(" %u", dev);
				last = dev;
			}
			printf("\n");
		}
		return 0;
	}

	if (!strcmp(argv[2], "adm-cal") && argc >= 8) {
		uint32_t port = strtoul(argv[3], NULL, 0), dev = strtoul(argv[4], NULL, 0);
		uint32_t rate = strtoul(argv[5], NULL, 0), app = strtoul(argv[6], NULL, 0);
		struct buf b = { 0 };
		uint8_t hdr[16];
		int ret;

		buf_add(&b, NULL, sizeof(hdr));
		ret = audproc(dev, rate, app, &b, 1);
		if (ret && ret != -ENOENT) {
			fprintf(stderr, "device %u: bad calibration data\n", dev);
			return 1;
		}
		for (int i = 8; i < argc; i++) {
			if (set_param(&b, sizeof(hdr), argv[i])) {
				fprintf(stderr, "%s: no such 4-byte parameter\n", argv[i]);
				return 1;
			}
		}
		wr32(hdr, QCAL_MAGIC);
		wr32(hdr + 4, port);
		wr32(hdr + 8, copp_topology(dev, app));
		wr32(hdr + 12, b.len - sizeof(hdr));
		memcpy(b.data, hdr, sizeof(hdr));
		printf("device %u rate %u app %#x: topology %#x, %zu bytes of parameters%s\n", dev, rate, app,
		       rd32(hdr + 8), b.len - sizeof(hdr), ret ? " (no calibration)" : "");
		return write_file(argv[7], b.data, b.len);
	}

	if (!strcmp(argv[2], "asm-cal") && argc == 6) {
		uint32_t fe = strtoul(argv[3], NULL, 0), app = strtoul(argv[4], NULL, 0);
		struct buf b = { 0 };
		uint8_t hdr[16];
		int ret;

		buf_add(&b, NULL, sizeof(hdr));
		ret = audstream(app, &b, 1);
		if (ret && ret != -ENOENT) {
			fprintf(stderr, "app %#x: bad calibration data\n", app);
			return 1;
		}
		wr32(hdr, QCAL_MAGIC);
		wr32(hdr + 4, fe);
		wr32(hdr + 8, popp_topology(app));
		wr32(hdr + 12, b.len - sizeof(hdr));
		memcpy(b.data, hdr, sizeof(hdr));
		printf("app %#x: topology %#x, %zu bytes of parameters%s\n", app, rd32(hdr + 8),
		       b.len - sizeof(hdr), ret ? " (no calibration)" : "");
		return write_file(argv[5], b.data, b.len);
	}

	if (!strcmp(argv[2], "voice-cal") && argc == 7) {
		uint32_t tx = strtoul(argv[3], NULL, 0), rx = strtoul(argv[4], NULL, 0);
		struct buf b = { 0 };

		if (voice_cal(tx, rx, strtoul(argv[5], NULL, 0), &b)) {
			fprintf(stderr, "devices %u/%u: bad calibration data\n", tx, rx);
			return 1;
		}
		return write_file(argv[6], b.data, b.len);
	}

	if ((!strcmp(argv[2], "adm-topologies") || !strcmp(argv[2], "asm-topologies")) && argc == 4) {
		uint32_t size;
		const uint8_t *p = find_prop(-1, argv[2][1] == 'd' ? PROP_ADM_TOPOLOGY_DEFS : PROP_ASM_TOPOLOGY_DEFS,
					     &size, NULL);

		if (!p) {
			fprintf(stderr, "no topology definitions\n");
			return 1;
		}
		printf("%u topologies, %u bytes\n", size >= 4 ? rd32(p) : 0, size);
		return write_file(argv[3], p, size);
	}

	usage();
	return 1;
}
