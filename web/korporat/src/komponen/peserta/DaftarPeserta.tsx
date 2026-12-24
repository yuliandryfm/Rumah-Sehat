"use client";

import {
  Alert,
  Button,
  ChevronCell,
  ChevronHeader,
  ClickableRow,
  DataTable,
  EmptyState,
  Icon,
  PageHeader,
  Select,
  Skeleton,
  TwoLineCell,
} from "@rs/ui";
import Link from "next/link";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienGrup, type KlienGrup, type RujukanGrup } from "../../lib/grup/klien.ts";
import { kelasKategoriGrup, ruteGrup, ringkasGrup, RUTE_DAFTAR_GRUP } from "../../lib/grup/model.ts";
import { inisial } from "../../lib/inisial.ts";
import { TabPeserta } from "./TabPeserta.tsx";
import { GRUP_TAMPIL_MAKS, useSemuaGrup } from "./useSemuaGrup.ts";
import { buatKlienPeserta, type Gagal, type KlienPeserta, type RingkasanPeserta } from "../../lib/peserta/klien.ts";
import { PANJANG_CARI_MAKS, RUTE_IMPOR_PESERTA, RUTE_TAMBAH_PESERTA, rutePeserta, tampilNomorTersamar } from "../../lib/peserta/model.ts";
import { KepalaHero } from "../KepalaHero.tsx";

export interface DaftarPesertaProps {
  readonly csrfToken: string;
  /** Tampilkan pemberitahuan "peserta dihapus" (datang dari detail setelah hapus). */
  readonly dihapus?: boolean;
  /** Jeda sebelum pencarian dikirim saat mengetik (ms). Enter mengirim seketika. */
  readonly jedaCari?: number;
  /** Hanya untuk test. */
  readonly klien?: KlienPeserta;
  readonly klienGrup?: KlienGrup;
  readonly arahkan?: (url: string) => void;
}

/** Saringan grup: semua peserta, hanya yang tanpa grup, atau satu grup (CR-051 P3, `group_id` / `ungrouped`). */
type Saring = { readonly jenis: "semua" } | { readonly jenis: "tanpa" } | { readonly jenis: "grup"; readonly id: string };
const SEMUA: Saring = { jenis: "semua" };
/** Jumlah grup di panel kiri; sisanya lewat tab Grup dan saringan. */
const GRUP_DI_PANEL = 6;
const NILAI_TANPA = "__tanpa__";

const keQuery = (s: Saring) => (s.jenis === "grup" ? { grupId: s.id } : s.jenis === "tanpa" ? { tanpaGrup: true } : {});

/** Jeda bawaan pencarian sambil mengetik: cukup untuk tidak meminta per huruf, tetap terasa langsung. */
const JEDA_CARI_BAWAAN = 300;

/** Nilai kosong: tanda pisah dengan teks "Tidak ada" untuk pembaca layar. */
function TanpaNilai() {
  return (
    <>
      <span aria-hidden="true">—</span>
      <span className="rs-sr-only">Tidak ada</span>
    </>
  );
}

/** Sel kontak tersamar; kosong tampil tanda pisah redup. */
function SelKontak({ nilai }: { nilai: string | null | undefined }) {
  if (nilai === null || nilai === undefined || nilai === "") {
    return (
      <span className="kp-tanpa-nilai">
        <TanpaNilai />
      </span>
    );
  }
  return <>{nilai}</>;
}

/** Kolom Grup: dua nama pertama sebagai butir, sisanya "+N" (CR-051 P3). */
function SelGrup({ groups, label }: { readonly groups: readonly RujukanGrup[]; readonly label?: string }) {
  if (groups.length === 0) {
    return (
      <span className="kp-tanpa-nilai">
        <span aria-hidden="true">—</span>
        <span className="rs-sr-only">Tidak ada grup</span>
      </span>
    );
  }
  const { nama, sisa } = ringkasGrup(groups);
  return (
    <ul className="kp-butir-daftar kp-butir-daftar--rapat" {...(label === undefined ? {} : { "aria-label": label })}>
      {nama.map((n, i) => (
        <li key={`${String(i)}-${n}`} className={`kp-chip ${kelasKategoriGrup(n)}`}>
          {n}
        </li>
      ))}
      {sisa > 0 ? (
        <li className="kp-chip">
          <span aria-hidden="true">+{sisa}</span>
          <span className="rs-sr-only">dan {sisa} grup lain</span>
        </li>
      ) : null}
    </ul>
  );
}

const ada = (s: string | null | undefined): s is string => s !== null && s !== undefined && s !== "";

/**
 * Daftar peserta perusahaan (CR-051 P2, US-1918 AC1-AC2; mockup menu Peserta yang disetujui user, KEPUTUSAN-1432):
 * kepala "Peserta" dengan tombol utama "Tambah peserta", pencarian nama/email/nomor HP/nomor induk karyawan, tabel
 * urut nama dengan kontak tersamar dari server (KEPUTUSAN-1422), dan "Muat lebih banyak" (paginasi kursor 20 per
 * halaman). Seluruh baris dapat diklik ke detail (KEPUTUSAN-1447). Kolom Grup, panel Grup di kiri (disembunyikan di bawah 1200 px), dan saringan grup (`group_id` / `ungrouped`) dari P3;
 * tombol "Impor berkas" menyusul bersama halamannya di P5 (TD-520). Data hanya di memori halaman. Perusahaan yang
 * belum Aktif dijawab server 403 dan tampil sebagai layar akses (US-1918 AC12). Isolasi data perusahaan ditegakkan API
 * Rust (ADR-028), bukan layar ini.
 */
export function DaftarPeserta({ csrfToken, dihapus = false, jedaCari = JEDA_CARI_BAWAAN, klien, klienGrup, arahkan }: DaftarPesertaProps) {
  const api = useMemo(() => klien ?? buatKlienPeserta(csrfToken), [klien, csrfToken]);
  const apiGrup = useMemo(() => klienGrup ?? buatKlienGrup(csrfToken), [klienGrup, csrfToken]);
  const { grup: semuaGrup, gagal: gagalGrup, terpotong: grupTerpotong, muatUlang: muatUlangGrup } = useSemuaGrup(apiGrup);
  const [saring, setSaring] = useState<Saring>(SEMUA);
  const idCari = useId();
  const idSaring = useId();
  const [teks, setTeks] = useState("");
  const [cari, setCari] = useState("");
  const [butir, setButir] = useState<readonly RingkasanPeserta[] | null>(null);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatLanjut, setGalatLanjut] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);
  // Nomor permintaan terakhir: jawaban pencarian lama yang tiba belakangan tidak menimpa hasil terbaru.
  const urutan = useRef(0);

  useEffect(() => {
    const nomor = ++urutan.current;
    setGalatLanjut(null);
    void (async () => {
      const h = await api.daftar({ ...(cari === "" ? {} : { q: cari }), ...keQuery(saring) });
      if (nomor !== urutan.current) return;
      if (h.ok) {
        setGalat(null);
        setButir(h.data.items);
        setLanjut(h.data.hasMore ? h.data.nextCursor : null);
      } else {
        setGalat(h);
        setButir(null);
        setLanjut(null);
      }
    })();
  }, [api, cari, saring]);

  useEffect(() => {
    const t = teks.trim();
    if (t === cari) return undefined;
    const pewaktu = setTimeout(() => {
      setCari(t);
    }, jedaCari);
    return () => {
      clearTimeout(pewaktu);
    };
  }, [teks, cari, jedaCari]);

  const muatLagi = async (): Promise<void> => {
    if (lanjut === null || memuat) return;
    const nomor = urutan.current;
    setMemuat(true);
    setGalatLanjut(null);
    const h = await api.daftar({ ...(cari === "" ? {} : { q: cari }), ...keQuery(saring), cursor: lanjut });
    setMemuat(false);
    if (nomor !== urutan.current) return;
    if (h.ok) {
      setButir((lama) => [...(lama ?? []), ...h.data.items]);
      setLanjut(h.data.hasMore ? h.data.nextCursor : null);
    } else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatLanjut(h);
  };

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const tombolTambah = (
    <div className="kp-baris-aksi">
      <Link className="rs-btn rs-btn--secondary" href={RUTE_IMPOR_PESERTA} prefetch={false}>
        <Icon name="description" />
        Impor dari berkas
      </Link>
      <Link className="rs-btn rs-btn--primary" href={RUTE_TAMBAH_PESERTA} prefetch={false}>
        <Icon name="add" />
        Tambah peserta
      </Link>
    </div>
  );

  const grupTersedia = semuaGrup ?? [];
  const namaSaring = saring.jenis === "grup" ? (grupTersedia.find((g) => g.corporate_participant_group_id === saring.id)?.name ?? "Grup") : "Tanpa grup";
  const nilaiSaring = saring.jenis === "semua" ? "" : saring.jenis === "tanpa" ? NILAI_TANPA : saring.id;
  const pilihSaring = (n: string) => {
    setSaring(n === "" ? SEMUA : n === NILAI_TANPA ? { jenis: "tanpa" } : { jenis: "grup", id: n });
  };
  const saringGrup = (
    <div className="kp-saring-grup">
      <label htmlFor={idSaring} className="kp-saring-grup__label">
        Grup:
      </label>
      <Select
        id={idSaring}
        className="kp-saring-grup__pilih"
        value={nilaiSaring}
        options={[
          { value: "", label: "Semua grup" },
          { value: NILAI_TANPA, label: "Tanpa grup" },
          ...grupTersedia.map((g) => ({ value: g.corporate_participant_group_id, label: g.name })),
        ]}
        onChange={pilihSaring}
      />
    </div>
  );
  const chipSaring =
    saring.jenis === "semua" ? null : (
      <div className="kp-toolbar kp-toolbar--saring">
        <span className="kp-chip-saring">
          Grup: {namaSaring}
          <button type="button" className="kp-chip-saring__hapus" aria-label="Hapus saringan grup" onClick={() => { setSaring(SEMUA); }}>
            <Icon name="close" size={16} />
          </button>
        </span>
        {saring.jenis === "grup" ? (
          <Link href={ruteGrup(saring.id)} prefetch={false}>
            Buka halaman grup
          </Link>
        ) : null}
      </div>
    );
  // Kotak ikon berwarna kategori (arah B): hiasan, nama grup tetap tertulis. `kategori` null = tanpa kotak (Tanpa grup).
  const item = (label: string, aktif: boolean, klik: () => void, kategori: string | null, jumlah?: number) => (
    <li key={label}>
      <button type="button" className="kp-item-grup" onClick={klik} {...(aktif ? { "aria-current": "true" as const } : {})}>
        {kategori === null ? null : (
          <span className={`kp-titik-grup ${kategori}`} aria-hidden="true">
            <Icon name="group" size={16} />
          </span>
        )}
        <span className="kp-item-grup__nama">{label}</span>
        {jumlah === undefined ? null : <span className="kp-item-grup__jumlah">{jumlah}</span>}
      </button>
    </li>
  );
  const panelGrup = (
    <nav className="kp-panel kp-panel-grup" aria-labelledby="judul-panel-grup">
      <div className="kp-panel-grup__kepala">
        <h2 id="judul-panel-grup">Grup</h2>
        <Link className="rs-btn rs-btn--text" href={RUTE_DAFTAR_GRUP} prefetch={false}>
          Kelola
        </Link>
      </div>
      <ul>
        {item("Semua peserta", saring.jenis === "semua", () => { setSaring(SEMUA); }, "kp-kat-0")}
      </ul>
      {gagalGrup === null ? null : (
        <div className="kp-panel-grup__galat" role="alert">
          <p>Daftar grup tidak dapat dimuat.</p>
          <Button variant="text" onClick={muatUlangGrup}>
            Coba lagi
          </Button>
        </div>
      )}
      {grupTersedia.length === 0 ? null : (
        <ul>
          {grupTersedia.slice(0, GRUP_DI_PANEL).map((g) =>
            item(g.name, saring.jenis === "grup" && saring.id === g.corporate_participant_group_id, () => { setSaring({ jenis: "grup", id: g.corporate_participant_group_id }); }, kelasKategoriGrup(g.name), g.member_count),
          )}
        </ul>
      )}
      {grupTerpotong ? <p className="kp-kecil kp-tanpa-nilai">Hanya {GRUP_TAMPIL_MAKS} grup pertama yang ditampilkan.</p> : null}
      {grupTersedia.length > GRUP_DI_PANEL ? (
        <Link className="rs-btn rs-btn--text" href={RUTE_DAFTAR_GRUP} prefetch={false}>
          Lihat semua {grupTersedia.length} grup
        </Link>
      ) : null}
      <ul>{item("Tanpa grup", saring.jenis === "tanpa", () => { setSaring({ jenis: "tanpa" }); }, null)}</ul>
    </nav>
  );

  return (
    <section aria-labelledby="judul-peserta" className="kp-halaman">
      <KepalaHero ilustrasi="peserta">
        <PageHeader
          title="Peserta"
          titleId="judul-peserta"
          description="Data karyawan yang dapat Anda ikutkan dalam pesanan. Hasil pemeriksaan peserta tidak pernah tampil di sini."
          actions={tombolTambah}
        />
      </KepalaHero>
      <TabPeserta aktif="peserta" />
      {dihapus ? (
        <Alert variant="success" title="Peserta dihapus">
          Peserta tidak tampil lagi di daftar dan tidak dapat dipilih untuk pesanan baru. Pesanan yang sudah dikonfirmasi tidak berubah.
        </Alert>
      ) : null}
      <div className="kp-peserta-kolom">
        {panelGrup}
      <div className="kp-panel kp-panel--tabel">
        <form
          role="search"
          aria-label="Cari peserta"
          className="kp-toolbar"
          onSubmit={(e) => {
            e.preventDefault();
            setCari(teks.trim());
          }}
        >
          <div className="kp-cari">
            <Icon name="search" className="kp-cari__ikon" />
            <label htmlFor={idCari} className="rs-sr-only">
              Cari peserta
            </label>
            <input
              id={idCari}
              type="search"
              className="rs-field__input kp-cari__isian"
              placeholder="Cari nama, email, nomor HP, atau nomor induk karyawan"
              autoComplete="off"
              maxLength={PANJANG_CARI_MAKS}
              value={teks}
              onChange={(e) => {
                setTeks(e.target.value);
              }}
            />
          </div>
          {saringGrup}
        </form>
        {chipSaring}
        {galat === null ? null : (
          <div className="kp-panel__isi">
            <Alert variant="danger" title="Daftar peserta tidak dapat dimuat">
              {galat.pesan}
            </Alert>
          </div>
        )}
        {butir === null && galat === null ? (
          <div className="kp-panel__isi">
            <Skeleton lines={4} />
          </div>
        ) : null}
        {butir !== null && butir.length === 0 && cari === "" && saring.jenis !== "semua" ? (
          <EmptyState
            title={saring.jenis === "tanpa" ? "Semua peserta sudah masuk grup" : "Grup ini belum punya anggota"}
            titleId="judul-peserta-saring-kosong"
            icon="group"
            description={
              saring.jenis === "tanpa"
                ? "Tidak ada peserta yang belum punya grup."
                : "Tambahkan peserta ke grup dari halaman grupnya."
            }
            action={
              <Button variant="secondary" onClick={() => { setSaring(SEMUA); }}>
                Tampilkan semua peserta
              </Button>
            }
          />
        ) : null}
        {butir !== null && butir.length === 0 && cari === "" && saring.jenis === "semua" ? (
          <EmptyState
            title="Belum ada peserta"
            titleId="judul-peserta-kosong"
            icon="group"
            description="Isi data karyawan sekali, satu per satu atau sekaligus dari berkas CSV, lalu pakai berulang untuk pesanan layanan kesehatan."
            action={
              <div className="kp-baris-aksi kp-impor__aksi-kosong">
                <Link className="rs-btn rs-btn--secondary" href={RUTE_IMPOR_PESERTA} prefetch={false}>
                  Impor dari berkas CSV
                </Link>
                <Link className="rs-btn rs-btn--secondary" href={RUTE_TAMBAH_PESERTA} prefetch={false}>
                  Tambah peserta
                </Link>
              </div>
            }
          />
        ) : null}
        {butir !== null && butir.length === 0 && cari !== "" ? (
          <EmptyState
            title="Tidak ada peserta yang cocok"
            titleId="judul-peserta-tidak-cocok"
            icon="search"
            description="Periksa ejaan, atau cari dengan email, nomor HP, atau nomor induk karyawan."
            action={
              <Button
                variant="secondary"
                onClick={() => {
                  setTeks("");
                  setCari("");
                }}
              >
                Hapus pencarian
              </Button>
            }
          />
        ) : null}
        {butir !== null && butir.length > 0 ? (
          <DataTable framed={false} className="rs-tabel-ringkas kp-tabel-ringkas" caption={cari === "" ? "Peserta perusahaan Anda, urut nama" : "Hasil pencarian peserta, urut nama"}>
            <thead>
              <tr>
                <th scope="col">Nama</th>
                <th scope="col" className="rs-kol-lebar">
                  Email
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Nomor HP
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Grup
                </th>
                <ChevronHeader />
              </tr>
            </thead>
            <tbody>
              {butir.map((p) => (
                <ClickableRow key={p.corporate_participant_id}>
                  <td>
                    <div className="kp-nama-ava">
                      {/* Avatar inisial arah B: hiasan; huruf dari atribut lewat CSS supaya teks sel tetap nama saja. */}
                      <span className="kp-ava" data-inisial={inisial(p.full_name)} aria-hidden="true" />
                      <span className="kp-nama-ava__teks">
                        <TwoLineCell
                          primary={
                            <Link className="kp-tautan-nama" href={rutePeserta(p.corporate_participant_id)} prefetch={false} data-row-link="">
                              {p.full_name}
                            </Link>
                          }
                          secondary={
                            // Baris kedua selalu ada supaya tinggi baris rata (tinjauan visual P2).
                            ada(p.employee_number) ? (
                              `No. induk ${p.employee_number}`
                            ) : (
                              <>
                                No. induk <TanpaNilai />
                              </>
                            )
                          }
                        />
                        {/* Ponsel (TD-1140, KEPUTUSAN-2220): kolom sekunder tampil berlabel di bawah nama; CSS menampilkan salah satunya. */}
                        <dl className="rs-ringkas-ponsel">
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Email</dt>
                            <dd>
                              <SelKontak nilai={p.email_masked} />
                            </dd>
                          </div>
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Nomor HP</dt>
                            <dd className="kp-angka">
                              <SelKontak nilai={ada(p.phone_masked) ? tampilNomorTersamar(p.phone_masked) : null} />
                            </dd>
                          </div>
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Grup</dt>
                            <dd>
                              <SelGrup groups={p.groups} />
                            </dd>
                          </div>
                        </dl>
                      </span>
                    </div>
                  </td>
                  <td className="rs-kol-lebar">
                    <SelKontak nilai={p.email_masked} />
                  </td>
                  <td className="kp-angka rs-kol-lebar">
                    <SelKontak nilai={ada(p.phone_masked) ? tampilNomorTersamar(p.phone_masked) : null} />
                  </td>
                  <td className="rs-kol-lebar">
                    <SelGrup groups={p.groups} label="Grup peserta" />
                  </td>
                  <ChevronCell />
                </ClickableRow>
              ))}
            </tbody>
          </DataTable>
        ) : null}
      </div>
      </div>
      {galatLanjut === null ? null : (
        <Alert variant="danger" title="Peserta berikutnya tidak dapat dimuat">
          {galatLanjut.pesan}
        </Alert>
      )}
      {lanjut === null ? null : (
        <p className="kp-baris-aksi">
          <Button variant="secondary" onClick={() => void muatLagi()} loading={memuat} loadingLabel="Memuat...">
            Muat lebih banyak
          </Button>
        </p>
      )}
    </section>
  );
}
