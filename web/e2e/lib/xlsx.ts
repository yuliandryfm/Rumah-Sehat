// Pembangun buku kerja XLSX minimal untuk E2E impor peserta (US-1907 AC1, AC3, AC11). Hanya node:zlib (deflate mentah
// dan crc32), tanpa dependensi baru dan tanpa berkas biner di repo. Data sintetis saja.

import { crc32, deflateRawSync } from "node:zlib";

/** Isi sel: teks sebaris, angka tanpa gaya, atau serial tanggal Excel bergaya tanggal (numFmt 14). */
export type Sel = { readonly teks: string } | { readonly angka: number } | { readonly tanggal: number };

export interface Entri {
  readonly nama: string;
  readonly isi: Buffer;
  /** `false` = stored (tanpa kompresi). */
  readonly deflate?: boolean;
}

/** Arsip ZIP dari entri (header lokal, direktori pusat, akhir direktori pusat; tanpa ZIP64). */
export function zip(entri: readonly Entri[]): Buffer {
  const lokal: Buffer[] = [];
  const pusat: Buffer[] = [];
  let offset = 0;
  for (const e of entri) {
    const nama = Buffer.from(e.nama, "utf8");
    const data = e.deflate === false ? e.isi : deflateRawSync(e.isi);
    const metode = e.deflate === false ? 0 : 8;
    const crc = crc32(e.isi);
    const h = Buffer.alloc(30);
    h.writeUInt32LE(0x04034b50, 0);
    h.writeUInt16LE(20, 4);
    h.writeUInt16LE(0, 6);
    h.writeUInt16LE(metode, 8);
    h.writeUInt32LE(0, 10);
    h.writeUInt32LE(crc, 14);
    h.writeUInt32LE(data.length, 18);
    h.writeUInt32LE(e.isi.length, 22);
    h.writeUInt16LE(nama.length, 26);
    h.writeUInt16LE(0, 28);
    lokal.push(h, nama, data);
    const c = Buffer.alloc(46);
    c.writeUInt32LE(0x02014b50, 0);
    c.writeUInt16LE(20, 4);
    c.writeUInt16LE(20, 6);
    c.writeUInt16LE(0, 8);
    c.writeUInt16LE(metode, 10);
    c.writeUInt32LE(0, 12);
    c.writeUInt32LE(crc, 16);
    c.writeUInt32LE(data.length, 20);
    c.writeUInt32LE(e.isi.length, 24);
    c.writeUInt16LE(nama.length, 28);
    c.writeUInt32LE(offset, 42);
    pusat.push(c, nama);
    offset += h.length + nama.length + data.length;
  }
  const dir = Buffer.concat(pusat);
  const akhir = Buffer.alloc(22);
  akhir.writeUInt32LE(0x06054b50, 0);
  akhir.writeUInt16LE(entri.length, 8);
  akhir.writeUInt16LE(entri.length, 10);
  akhir.writeUInt32LE(dir.length, 12);
  akhir.writeUInt32LE(offset, 16);
  return Buffer.concat([...lokal, dir, akhir]);
}

const xml = (s: string) => s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

function kolom(i: number): string {
  return String.fromCharCode(65 + i);
}

function sel(ref: string, s: Sel): string {
  if ("teks" in s) return `<c r="${ref}" t="inlineStr"><is><t>${xml(s.teks)}</t></is></c>`;
  if ("angka" in s) return `<c r="${ref}"><v>${String(s.angka)}</v></c>`;
  return `<c r="${ref}" s="1"><v>${String(s.tanggal)}</v></c>`;
}

/** Bagian buku kerja satu lembar; `tambahan` disisipkan apa adanya (mis. entri makro atau zip bomb). */
export function bukuKerja(baris: readonly (readonly (Sel | null)[])[], tambahan: readonly Entri[] = []): Buffer {
  const isiLembar = baris
    .map((b, r) => `<row r="${String(r + 1)}">${b.map((s, c) => (s === null ? "" : sel(`${kolom(c)}${String(r + 1)}`, s))).join("")}</row>`)
    .join("");
  const ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
  const rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
  const bagian: Entri[] = [
    {
      nama: "[Content_Types].xml",
      isi: Buffer.from(
        '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' +
          '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>' +
          '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>' +
          '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>',
      ),
    },
    {
      nama: "_rels/.rels",
      isi: Buffer.from(
        `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>`,
      ),
    },
    {
      nama: "xl/workbook.xml",
      isi: Buffer.from(`<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="${ns}" xmlns:r="${rel}"><sheets><sheet name="Peserta" sheetId="1" r:id="rId1"/></sheets></workbook>`),
    },
    {
      nama: "xl/_rels/workbook.xml.rels",
      isi: Buffer.from(
        `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${rel}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="${rel}/styles" Target="styles.xml"/></Relationships>`,
      ),
    },
    {
      nama: "xl/styles.xml",
      isi: Buffer.from(`<?xml version="1.0" encoding="UTF-8"?><styleSheet xmlns="${ns}"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>`),
    },
    { nama: "xl/worksheets/sheet1.xml", isi: Buffer.from(`<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="${ns}"><sheetData>${isiLembar}</sheetData></worksheet>`) },
  ];
  return zip([...bagian, ...tambahan]);
}

/** Serial tanggal Excel sistem 1900 untuk tanggal kalender (UTC), berlaku untuk tanggal setelah 1900-03-01. */
export function serialExcel(tahun: number, bulan: number, hari: number): number {
  return Math.round((Date.UTC(tahun, bulan - 1, hari) - Date.UTC(1899, 11, 30)) / 86_400_000);
}
