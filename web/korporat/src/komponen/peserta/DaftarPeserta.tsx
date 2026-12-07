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
  Skeleton,
  TwoLineCell,
} from "@rs/ui";
import Link from "next/link";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienPeserta, type Gagal, type KlienPeserta, type RingkasanPeserta } from "../../lib/peserta/klien.ts";
import { PANJANG_CARI_MAKS, RUTE_TAMBAH_PESERTA, rutePeserta, tampilNomorTersamar } from "../../lib/peserta/model.ts";

export interface DaftarPesertaProps {
  readonly csrfToken: string;
  /** Tampilkan pemberitahuan "peserta dihapus" (datang dari detail setelah hapus). */
  readonly dihapus?: boolean;
  /** Jeda sebelum pencarian dikirim saat mengetik (ms). Enter mengirim seketika. */
  readonly jedaCari?: number;
  /** Hanya untuk test. */
  readonly klien?: KlienPeserta;
  readonly arahkan?: (url: string) => void;
}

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

const ada = (s: string | null | undefined): s is string => s !== null && s !== undefined && s !== "";

/**
 * Daftar peserta perusahaan (CR-051 P2, US-1918 AC1-AC2; mockup menu Peserta yang disetujui user, KEPUTUSAN-1432):
 * kepala "Peserta" dengan tombol utama "Tambah peserta", pencarian nama/email/nomor HP/nomor induk karyawan, tabel
 * urut nama dengan kontak tersamar dari server (KEPUTUSAN-1422), dan "Muat lebih banyak" (paginasi kursor 20 per
 * halaman). Seluruh baris dapat diklik ke detail (KEPUTUSAN-1447). Kolom dan panel grup menyusul di P3 (TD-512);
 * tombol "Impor berkas" menyusul bersama halamannya di P5 (TD-520). Data hanya di memori halaman. Perusahaan yang
 * belum Aktif dijawab server 403 dan tampil sebagai layar akses (US-1918 AC12). Isolasi data perusahaan ditegakkan API
 * Rust (ADR-028), bukan layar ini.
 */
export function DaftarPeserta({ csrfToken, dihapus = false, jedaCari = JEDA_CARI_BAWAAN, klien, arahkan }: DaftarPesertaProps) {
  const api = useMemo(() => klien ?? buatKlienPeserta(csrfToken), [klien, csrfToken]);
  const idCari = useId();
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
      const h = await api.daftar(cari === "" ? {} : { q: cari });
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
  }, [api, cari]);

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
    const h = await api.daftar({ ...(cari === "" ? {} : { q: cari }), cursor: lanjut });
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
    <Link className="rs-btn rs-btn--primary" href={RUTE_TAMBAH_PESERTA} prefetch={false}>
      <Icon name="add" />
      Tambah peserta
    </Link>
  );

  return (
    <section aria-labelledby="judul-peserta" className="kp-halaman">
      <PageHeader
        title="Peserta"
        titleId="judul-peserta"
        description="Data karyawan yang dapat Anda ikutkan dalam pesanan. Hasil pemeriksaan peserta tidak pernah tampil di sini."
        actions={tombolTambah}
      />
      {dihapus ? (
        <Alert variant="success" title="Peserta dihapus">
          Peserta tidak tampil lagi di daftar dan tidak dapat dipilih untuk pesanan baru. Pesanan yang sudah dikonfirmasi tidak berubah.
        </Alert>
      ) : null}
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
        </form>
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
        {butir !== null && butir.length === 0 && cari === "" ? (
          <EmptyState
            title="Belum ada peserta"
            titleId="judul-peserta-kosong"
            icon="group"
            description="Isi data karyawan sekali, lalu pakai berulang untuk pesanan layanan kesehatan."
            action={
              <Link className="rs-btn rs-btn--secondary" href={RUTE_TAMBAH_PESERTA} prefetch={false}>
                Tambah peserta
              </Link>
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
          <DataTable framed={false} caption={cari === "" ? "Peserta perusahaan Anda, urut nama" : "Hasil pencarian peserta, urut nama"}>
            <thead>
              <tr>
                <th scope="col">Nama</th>
                <th scope="col">Email</th>
                <th scope="col">Nomor HP</th>
                <ChevronHeader />
              </tr>
            </thead>
            <tbody>
              {butir.map((p) => (
                <ClickableRow key={p.corporate_participant_id}>
                  <td>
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
                  </td>
                  <td>
                    <SelKontak nilai={p.email_masked} />
                  </td>
                  <td className="kp-angka">
                    <SelKontak nilai={ada(p.phone_masked) ? tampilNomorTersamar(p.phone_masked) : null} />
                  </td>
                  <ChevronCell />
                </ClickableRow>
              ))}
            </tbody>
          </DataTable>
        ) : null}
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
