"use client";

import { Alert, Badge, Button, DataTable, Icon, PageHeader, Select, Stepper, type IconName } from "@rs/ui";
import Link from "next/link";
import { useEffect, useId, useMemo, useRef, useState, type DragEvent, type ReactNode } from "react";
import { buatKlienGrup, type KlienGrup } from "../../lib/grup/klien.ts";
import { ruteGrup } from "../../lib/grup/model.ts";
import {
  KODE_ID_IMPOR_DIPAKAI,
  KODE_IMPOR_BERUBAH,
  buatKlienImpor,
  type BarisImpor,
  type GagalImpor,
  type HasilImpor,
  type KlienImpor,
  type PratinjauImpor,
} from "../../lib/impor/klien.ts";
import {
  BARIS_MAKS,
  JENIS_XLSX,
  KOLOM_BERKAS,
  LABEL_STATUS,
  NADA_STATUS,
  angka,
  periksaBerkas,
  teksBeda,
  teksGalatBaris,
  teksUkuran,
  unduhTemplat,
  type StatusBaris,
} from "../../lib/impor/model.ts";
import { RUTE_DAFTAR_PESERTA } from "../../lib/peserta/model.ts";
import { uuidv7 } from "../../lib/uuidv7.ts";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { useSemuaGrup } from "./useSemuaGrup.ts";

export interface ImporPesertaProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienImpor;
  readonly klienGrup?: KlienGrup;
  readonly arahkan?: (url: string) => void;
  readonly buatId?: () => string;
}

const LANGKAH = ["Pilih berkas", "Periksa hasil", "Selesai"] as const;
/** Baris pratinjau yang ditampilkan per tambahan (berkas paling banyak 2.000 baris). */
const BARIS_PER_TAMPIL = 100;

type Saring = "semua" | "masalah";

interface Pratinjau {
  readonly data: PratinjauImpor;
  /** ID impor untuk pratinjau ini; dipakai ulang untuk setiap kiriman konfirmasi sampai berhasil (KU-05). */
  readonly id: string;
}

/**
 * Impor peserta dari berkas Excel (.xlsx) atau CSV (CR-051 P5, US-1907; KR-30-KR-32 disesuaikan ke daftar peserta perusahaan, KEPUTUSAN-1431).
 * Tiga langkah: pilih berkas (templat, grup tujuan opsional) → periksa hasil per baris (ringkasan baru/sudah terdaftar/
 * perlu diperbaiki/ganda, galat per baris tanpa isi sel) → selesai. Pratinjau tidak menyimpan apa pun; konfirmasi
 * mengirim ulang berkas yang sama bersama `preview_version`. Data berubah sejak pratinjau (`3132`) memuat pratinjau baru
 * otomatis dan meminta HR memeriksa lagi. Berkas hanya di memori halaman (tanpa `localStorage`/`sessionStorage`).
 */
export function ImporPeserta({ csrfToken, klien, klienGrup, arahkan, buatId = uuidv7 }: ImporPesertaProps) {
  const api = useMemo(() => klien ?? buatKlienImpor(csrfToken), [klien, csrfToken]);
  const apiGrup = useMemo(() => klienGrup ?? buatKlienGrup(csrfToken), [klienGrup, csrfToken]);
  const semuaGrup = useSemuaGrup(apiGrup);
  const [langkah, setLangkah] = useState(0);
  const [berkas, setBerkas] = useState<File | null>(null);
  const [grupId, setGrupId] = useState<string>("");
  const [galatBerkas, setGalatBerkas] = useState<string | null>(null);
  const [galat, setGalat] = useState<GagalImpor | null>(null);
  const [peringatan, setPeringatan] = useState<string | null>(null);
  const [pratinjau, setPratinjau] = useState<Pratinjau | null>(null);
  const [hasil, setHasil] = useState<HasilImpor | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const judul = useRef<HTMLHeadingElement>(null);
  const [fokus, setFokus] = useState(0);

  useEffect(() => {
    if (fokus > 0) judul.current?.focus();
  }, [fokus]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const grupDipilih = grupId === "" ? null : grupId;
  const namaGrup = (id: string | null): string | null =>
    id === null ? null : (semuaGrup.grup?.find((g) => g.corporate_participant_group_id === id)?.name ?? null);

  const keLangkah = (n: number) => {
    setLangkah(n);
    setFokus((f) => f + 1);
  };

  const pilihBerkas = (f: File | null) => {
    setGalat(null);
    setPeringatan(null);
    if (f === null) return;
    const masalah = periksaBerkas(f);
    setGalatBerkas(masalah);
    setBerkas(masalah === null ? f : null);
  };

  const muatPratinjau = async (f: File, grup: string | null): Promise<boolean> => {
    const h = await api.pratinjau(f, grup);
    if (!h.ok) {
      setGalat(h);
      if (h.status === 404) semuaGrup.muatUlang();
      return false;
    }
    setPratinjau({ data: h.data, id: buatId() });
    return true;
  };

  const periksa = async () => {
    if (sibuk) return;
    setPeringatan(null);
    if (berkas === null) {
      setGalatBerkas(galatBerkas ?? "Pilih berkas Excel (.xlsx) atau CSV berisi data peserta.");
      return;
    }
    setSibuk(true);
    setGalat(null);
    const ok = await muatPratinjau(berkas, grupDipilih);
    setSibuk(false);
    if (ok) keLangkah(1);
  };

  const konfirmasi = async () => {
    if (sibuk || berkas === null || pratinjau === null) return;
    setSibuk(true);
    setGalat(null);
    setPeringatan(null);
    const h = await api.konfirmasi(berkas, {
      id: pratinjau.id,
      versi: pratinjau.data.preview_version,
      grupId: pratinjau.data.participant_group_id ?? null,
    });
    if (h.ok) {
      setSibuk(false);
      setHasil(h.data.hasil);
      keLangkah(2);
      return;
    }
    // Data berubah sejak pratinjau (`3132`) atau ID terpakai dengan isi lain (`3006`): pratinjau baru dengan ID baru,
    // HR memeriksa lagi sebelum konfirmasi. Grup tujuan hilang (`404`): kembali ke langkah 1.
    if (h.kode === KODE_IMPOR_BERUBAH || h.kode === KODE_ID_IMPOR_DIPAKAI) {
      const ok = await muatPratinjau(berkas, pratinjau.data.participant_group_id ?? null);
      setSibuk(false);
      if (ok) setPeringatan(h.pesan);
      setFokus((f) => f + 1);
      return;
    }
    setSibuk(false);
    setGalat(h);
    if (h.status === 404) {
      semuaGrup.muatUlang();
      setGrupId("");
      keLangkah(0);
      return;
    }
    setFokus((f) => f + 1);
  };

  const ulang = () => {
    setBerkas(null);
    setPratinjau(null);
    setHasil(null);
    setGalat(null);
    setPeringatan(null);
    setGalatBerkas(null);
    keLangkah(0);
  };

  const DESKRIPSI = [
    "Tambahkan banyak karyawan sekaligus dari berkas Excel (.xlsx) atau CSV. Tidak ada data yang tersimpan sebelum Anda mengonfirmasi.",
    "Periksa hasil per baris. Hanya baris yang benar yang diimpor; peserta yang sudah terdaftar tidak digandakan.",
    "Peserta yang diimpor sudah ada di daftar peserta dan dapat dipilih untuk pesanan.",
  ] as const;

  return (
    <section aria-labelledby="judul-impor-peserta" className="kp-halaman kp-wizard kp-impor">
      <PageHeader
        title="Impor peserta"
        titleId="judul-impor-peserta"
        description={DESKRIPSI[langkah]}
        actions={
          langkah === 2 ? undefined : (
            <Link className="rs-btn rs-btn--text" href={RUTE_DAFTAR_PESERTA} prefetch={false}>
              Batalkan
            </Link>
          )
        }
      />
      <div className="kp-panel kp-wizard__langkah">
        <Stepper steps={LANGKAH} current={langkah} label="Langkah impor peserta" />
      </div>
      <div className={langkah === 0 ? "kp-wizard__isi" : "kp-wizard__isi kp-wizard__isi--penuh"}>
        <div className="kp-panel kp-wizard__utama">
          <h2 ref={judul} tabIndex={-1} className="kp-wizard__judul">
            {["Pilih berkas peserta", "Periksa hasil", "Impor selesai"][langkah]}
          </h2>
          {galat === null ? null : (
            <Alert variant="danger" title={langkah === 1 ? "Impor belum dikonfirmasi" : "Berkas belum dapat diproses"}>
              {galat.pesan}
            </Alert>
          )}
          {langkah === 0 ? (
            <LangkahBerkas
              berkas={berkas}
              galatBerkas={galatBerkas}
              ditolakServer={galat !== null && galat.kodeBerkas !== null}
              grupId={grupId}
              semuaGrup={semuaGrup}
              nonaktif={sibuk}
              pilihBerkas={pilihBerkas}
              pilihGrup={setGrupId}
            />
          ) : null}
          {langkah === 1 && pratinjau !== null ? (
            <LangkahPeriksa
              p={pratinjau.data}
              namaBerkas={berkas?.name ?? ""}
              namaGrup={namaGrup(pratinjau.data.participant_group_id ?? null)}
              peringatan={peringatan}
            />
          ) : null}
          {langkah === 2 && hasil !== null ? <LangkahSelesai h={hasil} namaGrup={namaGrup(hasil.participant_group_id ?? null)} ulang={ulang} /> : null}
          {langkah < 2 ? (
            <div className="kp-wizard__kaki">
              {langkah === 1 ? (
                <Button
                  variant="secondary"
                  onClick={() => {
                    setGalat(null);
                    setPeringatan(null);
                    keLangkah(0);
                  }}
                  disabled={sibuk}
                >
                  <Icon name="chevron_left" />
                  Ganti berkas
                </Button>
              ) : (
                <span />
              )}
              <span className="kp-wizard__posisi">{`Langkah ${String(langkah + 1)} dari ${String(LANGKAH.length)}`}</span>
              {langkah === 0 ? (
                <Button onClick={() => void periksa()} loading={sibuk} loadingLabel="Memeriksa berkas...">
                  Periksa berkas
                  <Icon name="chevron_right" />
                </Button>
              ) : (
                <TombolKonfirmasi p={pratinjau?.data ?? null} sibuk={sibuk} konfirmasi={() => void konfirmasi()} />
              )}
            </div>
          ) : null}
        </div>
        {langkah === 0 ? <PanduanKolom /> : null}
      </div>
    </section>
  );
}

function TombolKonfirmasi({ p, sibuk, konfirmasi }: { p: PratinjauImpor | null; sibuk: boolean; konfirmasi: () => void }) {
  if (p === null) return null;
  const c = p.counts;
  const adaEfek = c.new_count + c.added_to_group_count > 0;
  const label =
    c.new_count > 0
      ? `Impor ${angka(c.new_count)} peserta baru`
      : `Masukkan ${angka(c.added_to_group_count)} peserta ke grup`;
  if (!adaEfek) {
    return (
      <span className="kp-impor__tanpa-efek">
        <span className="kp-catatan" id="alasan-tanpa-efek">
          Tidak ada peserta baru atau anggota grup baru di berkas ini.
        </span>
        <Button disabled aria-describedby="alasan-tanpa-efek">
          Impor peserta
        </Button>
      </span>
    );
  }
  return (
    <Button onClick={konfirmasi} loading={sibuk} loadingLabel="Mengimpor...">
      {label}
    </Button>
  );
}

interface LangkahBerkasProps {
  readonly berkas: File | null;
  readonly galatBerkas: string | null;
  /** Server menolak seluruh berkas (isian `file`): zona ditandai, pesan di atas formulir. */
  readonly ditolakServer: boolean;
  readonly grupId: string;
  readonly semuaGrup: ReturnType<typeof useSemuaGrup>;
  readonly nonaktif: boolean;
  readonly pilihBerkas: (f: File | null) => void;
  readonly pilihGrup: (id: string) => void;
}

function LangkahBerkas({ berkas, galatBerkas, ditolakServer, grupId, semuaGrup, nonaktif, pilihBerkas, pilihGrup }: LangkahBerkasProps) {
  const dasar = useId();
  const idBerkas = `${dasar}-berkas`;
  const idGalat = `${dasar}-galat`;
  const idBantu = `${dasar}-bantu`;
  const idGrup = `${dasar}-grup`;
  const input = useRef<HTMLInputElement>(null);
  const [seret, setSeret] = useState(false);

  const jatuhkan = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setSeret(false);
    pilihBerkas(e.dataTransfer.files[0] ?? null);
  };

  return (
    <div className="kp-form kp-impor__berkas">
      <ol className="kp-impor__urutan">
        <li>
          <span className="kp-impor__nomor" aria-hidden="true">1</span>
          <div>
            <p className="kp-impor__urutan-judul">Unduh templat</p>
            <p className="kp-catatan">Templat berisi nama kolom yang dikenali dan dua baris contoh. Hapus baris contoh sebelum mengisi.</p>
            <Button
              variant="secondary"
              className="kp-impor__templat"
              onClick={() => {
                unduhTemplat();
              }}
            >
              <Icon name="download" />
              Unduh templat CSV
            </Button>
          </div>
        </li>
        <li>
          <span className="kp-impor__nomor" aria-hidden="true">2</span>
          <div>
            <p className="kp-impor__urutan-judul">Isi data karyawan</p>
            <p className="kp-catatan">
              Satu baris untuk satu karyawan, paling banyak {angka(BARIS_MAKS)} baris. Data dibaca dari lembar pertama. Di Excel,
              simpan sebagai <strong>Buku Kerja Excel (.xlsx)</strong> atau <strong>CSV UTF-8</strong>.
            </p>
          </div>
        </li>
        <li>
          <span className="kp-impor__nomor" aria-hidden="true">3</span>
          <div className="kp-impor__unggah">
            <label className="kp-impor__urutan-judul" htmlFor={idBerkas}>
              Pilih berkas Excel atau CSV
            </label>
            <div
              className="kp-impor__zona"
              data-seret={seret ? "ya" : undefined}
              data-galat={galatBerkas === null && !ditolakServer ? undefined : "ya"}
              onDragOver={(e) => {
                e.preventDefault();
                setSeret(true);
              }}
              onDragLeave={() => {
                setSeret(false);
              }}
              onDrop={jatuhkan}
            >
              <span className="kp-impor__zona-ikon" aria-hidden="true">
                <Icon name="description" size={28} />
              </span>
              {berkas === null ? (
                <div className="kp-impor__zona-teks">
                  <p className="kp-impor__zona-judul">Tarik berkas ke sini, atau</p>
                  <p className="kp-catatan" id={idBantu}>
                    Berkas .xlsx atau .csv, paling besar 2 MB
                  </p>
                </div>
              ) : (
                <div className="kp-impor__zona-teks">
                  <p className="kp-impor__zona-judul kp-impor__nama-berkas">{berkas.name}</p>
                  <p className="kp-catatan" id={idBantu}>
                    {teksUkuran(berkas.size)} · {ditolakServer ? "perbaiki berkas lalu pilih lagi" : "siap diperiksa"}
                  </p>
                </div>
              )}
              <input
                ref={input}
                id={idBerkas}
                className="kp-impor__input"
                type="file"
                accept={`.xlsx,.csv,text/csv,${JENIS_XLSX}`}
                disabled={nonaktif}
                aria-invalid={galatBerkas === null ? undefined : true}
                aria-describedby={galatBerkas === null ? idBantu : `${idGalat} ${idBantu}`}
                onChange={(e) => {
                  pilihBerkas(e.target.files?.[0] ?? null);
                  e.target.value = "";
                }}
              />
              <Button
                variant="secondary"
                onClick={() => input.current?.click()}
                disabled={nonaktif}
                aria-hidden="true"
                tabIndex={-1}
              >
                {berkas === null ? "Pilih berkas" : "Ganti berkas"}
              </Button>
            </div>
            {galatBerkas === null ? null : (
              <p className="rs-field__error" id={idGalat} role="alert">
                {galatBerkas}
              </p>
            )}
          </div>
        </li>
      </ol>
      <div className="rs-field kp-impor__grup">
        <label className="rs-field__label" htmlFor={idGrup}>
          Masukkan ke grup (opsional)
        </label>
        <Select
          id={idGrup}
          value={grupId}
          disabled={nonaktif || semuaGrup.grup === null}
          aria-describedby={`${idGrup}-bantu`}
          options={[
            { value: "", label: "Tanpa grup" },
            ...(semuaGrup.grup ?? []).map((g) => ({ value: g.corporate_participant_group_id, label: g.name })),
          ]}
          onChange={pilihGrup}
        />
        <p className="rs-field__hint" id={`${idGrup}-bantu`}>
          {semuaGrup.gagal === null
            ? "Peserta baru dan peserta yang sudah terdaftar di berkas ikut dimasukkan ke grup ini."
            : "Daftar grup belum dapat dimuat. Impor tetap bisa tanpa grup."}
        </p>
        {semuaGrup.gagal === null ? null : (
          <Button variant="text" onClick={semuaGrup.muatUlang}>
            Muat ulang daftar grup
          </Button>
        )}
      </div>
    </div>
  );
}

/** Panel kanan langkah 1: kolom yang dikenali (KEPUTUSAN-721 usulan). */
function PanduanKolom() {
  return (
    <aside className="kp-panel kp-panel-pilihan kp-impor__panduan" aria-labelledby="judul-kolom-berkas">
      <h2 id="judul-kolom-berkas">Kolom di berkas</h2>
      <dl>
        {KOLOM_BERKAS.map((k) => (
          <div key={k.nama}>
            <dt>
              <code className="kp-impor__kolom">{k.nama}</code>
              <span>{k.wajib}</span>
            </dt>
            <dd className="kp-kecil">{k.ket}</dd>
          </div>
        ))}
      </dl>
      <p className="kp-kecil kp-impor__catatan-kolom">
        Urutan kolom bebas. Kolom lain, termasuk NIK, diabaikan dan tidak disimpan. Untuk CSV, pemisah koma atau titik
        koma sama-sama diterima.
      </p>
    </aside>
  );
}

interface UbinImporProps {
  readonly ikon: IconName;
  readonly nada: "hijau" | "biru" | "jingga" | "amber";
  readonly label: string;
  readonly nilai: number;
  readonly detail: ReactNode;
}

function UbinImpor({ ikon, nada, label, nilai, detail }: UbinImporProps) {
  return (
    <li className={`kp-ubin kp-ubin--${nada}`}>
      <span className="kp-ubin__ikon">
        <Icon name={ikon} />
      </span>
      <div className="kp-ubin__isi">
        <p className="kp-ubin__label">{label}</p>
        <p className="kp-ubin__nilai">{angka(nilai)}</p>
        <p className="kp-ubin__detail">{detail}</p>
      </div>
    </li>
  );
}

function LangkahPeriksa({
  p,
  namaBerkas,
  namaGrup,
  peringatan,
}: {
  p: PratinjauImpor;
  namaBerkas: string;
  namaGrup: string | null;
  peringatan: string | null;
}) {
  const c = p.counts;
  const masalah = c.invalid_count + c.duplicate_count;
  // `discarded_columns` memuat kolom NIK juga bila ada; kolom NIK disebut terpisah.
  const kolomLain = p.discarded_columns.length - (p.nik_column_discarded ? 1 : 0);
  const [saring, setSaring] = useState<Saring>("semua");
  const [tampil, setTampil] = useState(BARIS_PER_TAMPIL);
  const baris = useMemo(
    () => (saring === "semua" ? p.rows : p.rows.filter((r) => r.status === "invalid" || r.status === "duplicate")),
    [p.rows, saring],
  );
  const gantiSaring = (s: Saring) => {
    setSaring(s);
    setTampil(BARIS_PER_TAMPIL);
  };
  const terlihat = baris.slice(0, tampil);
  return (
    <div className="kp-impor__periksa">
      {peringatan === null ? null : (
        <Alert variant="warning" title="Pratinjau diperbarui">
          {peringatan}
        </Alert>
      )}
      <p className="kp-catatan">
        <span className="kp-impor__nama-berkas">{namaBerkas}</span> · {angka(c.row_count)} baris data
        {namaGrup === null ? null : (
          <>
            {" "}
            · grup tujuan <strong>{namaGrup}</strong>
          </>
        )}
      </p>
      <ul className="kp-ubin-grid kp-impor__ringkas" aria-label="Ringkasan hasil pemeriksaan">
        <UbinImpor ikon="add" nada="hijau" label="Peserta baru" nilai={c.new_count} detail="Akan ditambahkan ke daftar peserta" />
        <UbinImpor ikon="group" nada="biru" label="Sudah terdaftar" nilai={c.matched_count} detail="Tidak digandakan, data tidak diubah" />
        <UbinImpor ikon="warning" nada="jingga" label="Perlu diperbaiki" nilai={c.invalid_count} detail="Tidak diimpor" />
        <UbinImpor ikon="description" nada="amber" label="Ganda" nilai={c.duplicate_count} detail="Tidak diimpor" />
      </ul>
      {namaGrup === null ? null : (
        <p className="kp-impor__info-grup">
          <Icon name="group" size={20} />
          <span>
            {c.added_to_group_count === 0 ? (
              <>
                Semua peserta di berkas ini sudah menjadi anggota grup <strong>{namaGrup}</strong>.
              </>
            ) : (
              <>
                <strong>{angka(c.added_to_group_count)} peserta</strong> akan dimasukkan ke grup <strong>{namaGrup}</strong>
                {c.matched_count + c.new_count > c.added_to_group_count ? " (yang lain sudah menjadi anggota)" : ""}.
              </>
            )}
          </span>
        </p>
      )}
      {masalah === 0 ? null : (
        <Alert variant="warning" title={`${angka(masalah)} baris tidak akan diimpor`}>
          Perbaiki baris yang ditandai di berkas lalu unggah ulang, atau lanjutkan tanpa baris itu dan impor sisanya.
        </Alert>
      )}
      {p.nik_column_discarded || p.discarded_columns.length > 0 ? (
        <Alert variant="info" title="Sebagian kolom diabaikan">
          {p.nik_column_discarded ? "Kolom NIK belum dapat diisi lewat impor dan tidak disimpan. " : ""}
          {kolomLain > 0 ? `${angka(kolomLain)} kolom lain tidak dikenali dan tidak disimpan.` : ""}
        </Alert>
      ) : null}
      <div className="kp-impor__kepala-tabel">
        <h3>Hasil per baris</h3>
        {masalah === 0 ? null : (
          <div className="kp-impor__saring" role="group" aria-label="Tampilkan baris">
            <button type="button" className="kp-impor__saring-tombol" aria-pressed={saring === "semua"} onClick={() => { gantiSaring("semua"); }}>
              Semua <span className="kp-angka">{angka(c.row_count)}</span>
            </button>
            <button type="button" className="kp-impor__saring-tombol" aria-pressed={saring === "masalah"} onClick={() => { gantiSaring("masalah"); }}>
              Tidak diimpor <span className="kp-angka">{angka(masalah)}</span>
            </button>
          </div>
        )}
      </div>
      <DataTable caption="Hasil pemeriksaan per baris berkas" className="kp-impor__tabel rs-tabel-ringkas kp-tabel-ringkas">
        <thead>
          <tr>
            <th scope="col" className="rs-dt__num">
              Baris
            </th>
            <th scope="col" className="rs-kol-lebar">
              Status
            </th>
            <th scope="col">Nama</th>
            <th scope="col" className="rs-kol-lebar">
              Email
            </th>
            <th scope="col" className="rs-kol-lebar">
              Nomor HP
            </th>
            <th scope="col" className="rs-kol-lebar">
              Keterangan
            </th>
          </tr>
        </thead>
        <tbody>
          {terlihat.map((r) => (
            <BarisPratinjau key={r.row_number} r={r} adaGrup={namaGrup !== null} />
          ))}
        </tbody>
      </DataTable>
      {baris.length > tampil ? (
        <div className="kp-wizard__kaki-tabel">
          <span className="kp-kecil">{`Menampilkan ${angka(tampil)} dari ${angka(baris.length)} baris`}</span>
          <Button
            variant="text"
            onClick={() => {
              setTampil((n) => n + BARIS_PER_TAMPIL);
            }}
          >
            Tampilkan {angka(Math.min(BARIS_PER_TAMPIL, baris.length - tampil))} baris berikutnya
          </Button>
        </div>
      ) : null}
    </div>
  );
}

function BarisPratinjau({ r, adaGrup }: { r: BarisImpor; adaGrup: boolean }) {
  const status = r.status as StatusBaris;
  const kosong = <span className="kp-tanpa-nilai">-</span>;
  const ket: string[] = [];
  if (status === "invalid" || status === "duplicate") {
    for (const i of r.issues) ket.push(teksGalatBaris(i.field, i.code, i.first_row));
  }
  if (status === "matched") {
    if (adaGrup) ket.push(r.already_in_group === true ? "Sudah anggota grup" : "Akan dimasukkan ke grup");
    const beda = teksBeda(r.differing_fields);
    if (beda !== null) ket.push(beda);
  }
  if (status === "new" && adaGrup) ket.push("Akan dimasukkan ke grup");
  const lencana = <Badge tone={NADA_STATUS[status]}>{LABEL_STATUS[status]}</Badge>;
  return (
    <tr data-status={status}>
      <td className="rs-dt__num">{r.row_number}</td>
      <td className="rs-kol-lebar">{lencana}</td>
      <td className="kp-impor__nama">
        {r.full_name === null ? kosong : <span>{r.full_name}</span>}
        {/* TD-1120 ponsel (<600 px): status, keterangan, email, dan nomor HP berlabel di bawah nama (pola KEPUTUSAN-1882),
            tanpa gulir menyamping yang menyembunyikan alasan penolakan. */}
        <dl className="rs-ringkas-ponsel">
          <div>
            <dt>Status</dt>
            <dd>{lencana}</dd>
          </div>
          {ket.length === 0 ? null : (
            <div className="rs-ringkas-ponsel__penuh kp-impor__ket">
              <dt>Keterangan</dt>
              <dd>
                <ul>
                  {ket.map((k) => (
                    <li key={k}>{k}</li>
                  ))}
                </ul>
              </dd>
            </div>
          )}
          <div className="rs-ringkas-ponsel__penuh">
            <dt>Email</dt>
            <dd>{r.email_masked ?? "-"}</dd>
          </div>
          <div className="rs-ringkas-ponsel__penuh">
            <dt>Nomor HP</dt>
            <dd>{r.phone_masked ?? "-"}</dd>
          </div>
        </dl>
      </td>
      <td className="rs-kol-lebar">{r.email_masked ?? kosong}</td>
      <td className="rs-kol-lebar">{r.phone_masked ?? kosong}</td>
      <td className="kp-impor__ket rs-kol-lebar">
        {ket.length === 0 ? (
          kosong
        ) : (
          <ul>
            {ket.map((k) => (
              <li key={k}>{k}</li>
            ))}
          </ul>
        )}
      </td>
    </tr>
  );
}

function LangkahSelesai({ h, namaGrup, ulang }: { h: HasilImpor; namaGrup: string | null; ulang: () => void }) {
  const c = h.counts;
  const tidak = c.invalid_count + c.duplicate_count;
  const grupId = h.participant_group_id ?? null;
  return (
    <div className="kp-impor__selesai">
      <p className="kp-dasbor__beres">
        <span className="kp-dasbor__beres-ikon" aria-hidden="true">
          <Icon name="check" />
        </span>
        <span>
          {c.new_count > 0 ? `${angka(c.new_count)} peserta baru ditambahkan ke daftar peserta.` : "Tidak ada peserta baru."}
          {namaGrup !== null || grupId !== null
            ? ` ${angka(c.added_to_group_count)} peserta dimasukkan ke grup ${namaGrup ?? "tujuan"}.`
            : ""}
        </span>
      </p>
      <dl className="kp-impor__hasil">
        <div>
          <dt>Peserta baru</dt>
          <dd className="kp-angka">{angka(c.new_count)}</dd>
        </div>
        <div>
          <dt>Sudah terdaftar</dt>
          <dd className="kp-angka">{angka(c.matched_count)}</dd>
        </div>
        <div>
          <dt>Tidak diimpor</dt>
          <dd className="kp-angka">{angka(tidak)}</dd>
        </div>
      </dl>
      {tidak === 0 ? null : (
        <p className="kp-catatan">
          {angka(tidak)} baris yang perlu diperbaiki atau ganda tidak diimpor. Perbaiki di berkas, lalu impor lagi: peserta yang
          sudah masuk tidak akan digandakan.
        </p>
      )}
      <div className="kp-baris-aksi kp-kiri">
        <Link className="rs-btn rs-btn--primary" href={grupId === null ? RUTE_DAFTAR_PESERTA : ruteGrup(grupId)} prefetch={false}>
          {grupId === null ? "Lihat daftar peserta" : "Lihat anggota grup"}
        </Link>
        <Button variant="secondary" onClick={ulang}>
          Impor berkas lain
        </Button>
      </div>
    </div>
  );
}
