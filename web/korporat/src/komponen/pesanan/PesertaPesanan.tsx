"use client";

import { gabungHalaman } from "@rs/api-client";
import { Alert, BADGE_SYMBOL, Badge, Button, DataTable, EmptyState, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useRef, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { angka } from "../../lib/impor/model.ts";
import type { Hasil } from "../../lib/hr/klien.ts";
import {
  buatKlienPesanan,
  type DetailPesanan,
  type Gagal,
  type HalamanPesertaPesanan,
  type KlienPesanan,
  type PesertaPesanan as Peserta,
  type RingkasanUndangan,
  type SaringanUndangan,
} from "../../lib/pesanan/klien.ts";
import { TEKS_PESERTA_TIDAK_TERDAFTAR, labelStatusPesanan, teksJumlahPeserta } from "../../lib/pesanan/model.ts";
import {
  chipUndangan,
  geserRingkasan,
  jumlahSaringan,
  keteranganUndangan,
  labelSaringan,
  labelStatusUndangan,
  teksTombolUndangan,
} from "../../lib/pesanan/undangan.ts";
import { TabPesanan } from "./TabPesanan.tsx";

export interface PesertaPesananProps {
  readonly csrfToken: string;
  /** ID pesanan dari URL (tidak dipercaya; server menjawab 404 untuk ID tidak sah, tidak ada, atau milik perusahaan lain). */
  readonly id: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/** Teks pilihan peserta pesanan: "Semua peserta aktif" atau nama grup saat konfirmasi. */
export function teksPilihanPeserta(d: DetailPesanan): string | null {
  const p = d.participant_selection;
  if (p === null || p === undefined) return null;
  if (p.kind === "all_participants") return "Semua peserta aktif saat konfirmasi";
  return `Grup: ${p.groups.map((g) => g.name).join(", ")}`;
}

interface SaringUndanganProps {
  readonly ringkasan: RingkasanUndangan;
  readonly aktif: SaringanUndangan | null;
  readonly ganti: (s: SaringanUndangan | null) => void;
}

/**
 * Ringkasan status undangan sekaligus saringan (TD-1360): chip ringkas bersimbol dan bertulisan (bukan warna saja),
 * "Perlu tindakan" pertama. Jumlah dari server untuk seluruh pesanan, bukan halaman yang sedang tampil.
 */
function SaringUndangan({ ringkasan, aktif, ganti }: SaringUndanganProps) {
  return (
    <div className="kp-saring-undangan" role="group" aria-label="Saring peserta menurut status undangan">
      {chipUndangan(ringkasan, aktif).map((c) => (
        <button
          key={c.kunci ?? "semua"}
          type="button"
          className={c.tone === null ? "kp-saring-undangan__chip" : `kp-saring-undangan__chip kp-saring-undangan__chip--${c.tone}`}
          aria-pressed={aktif === c.kunci}
          onClick={() => {
            ganti(c.kunci);
          }}
        >
          {c.tone === null ? null : (
            <span aria-hidden="true" className="kp-saring-undangan__simbol">
              {BADGE_SYMBOL[c.tone]}
            </span>
          )}
          <span>{c.label}</span>{" "}
          <span className="kp-saring-undangan__jumlah">
            {angka(c.jumlah)}
            {" "}
            <span className="rs-sr-only">peserta</span>
          </span>
        </button>
      ))}
    </div>
  );
}

/**
 * Tab Peserta detail pesanan (KR-26, US-1906 AC2, CR-051 §6.3): daftar peserta yang dibekukan saat konfirmasi, urut nama,
 * kontak tersamar (KEPUTUSAN-1422), beserta pilihan grup saat konfirmasi. Perubahan data atau anggota grup sesudah
 * konfirmasi tidak mengubah daftar ini. Pesanan perusahaan lain tampil sama dengan yang tidak ada (KU-03). Pesanan
 * sebelum CR-051 tidak punya daftar peserta (KEPUTUSAN-1427): tampil kosong dengan penjelasan. US-1908: status undangan
 * per peserta (terkirim, diterima, ditolak, gagal kirim, kedaluwarsa) dan aksi kirim ulang; tanpa data akun pasien (AC8).
 * TD-1360: ringkasan jumlah per status undangan seluruh pesanan sebagai chip saringan, "Perlu tindakan" (gagal kirim dan
 * kedaluwarsa) pertama, sehingga HR tidak perlu memeriksa halaman demi halaman. Peserta yang datanya sudah dihapus atau
 * dianonimkan tampil "Peserta tidak lagi terdaftar" tanpa nama, kontak, nomor induk, maupun aksi undangan; status
 * undangannya tetap tampil supaya jumlah chip sama dengan daftar (KEPUTUSAN-3106, TD-2081).
 */
export function PesertaPesanan({ csrfToken, id, klien, arahkan }: PesertaPesananProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [detail, setDetail] = useState<DetailPesanan | null>(null);
  const [butir, setButir] = useState<readonly Peserta[] | null>(null);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);
  /** Peserta yang undangannya sedang dikirim ulang (satu per satu). */
  const [mengirim, setMengirim] = useState<string | null>(null);
  /** Pemberitahuan sesudah kirim berhasil: nama peserta dan apakah ada undangan sebelumnya yang kini tidak berlaku. */
  const [terkirim, setTerkirim] = useState<{ readonly nama: string; readonly ulang: boolean } | null>(null);
  const [galatUndangan, setGalatUndangan] = useState<Gagal | null>(null);
  /** Ringkasan jumlah per status undangan seluruh pesanan (TD-1360); `null` = belum ada atau tidak dikirim server. */
  const [ringkasan, setRingkasan] = useState<RingkasanUndangan | null>(null);
  /** Saringan status undangan yang aktif; `null` = semua peserta. */
  const [saringan, setSaringan] = useState<SaringanUndangan | null>(null);
  const [menyaring, setMenyaring] = useState(false);
  /** Nomor permintaan halaman pertama terbaru: jawaban saringan lama yang datang terlambat diabaikan. */
  const permintaan = useRef(0);

  useEffect(() => {
    void (async () => {
      const [d, p] = await Promise.all([api.detail(id), api.peserta(id)]);
      if (!d.ok) {
        setGalat(d);
        return;
      }
      setDetail(d.data);
      if (!p.ok) {
        setGalat(p);
        return;
      }
      setButir(p.data.items);
      setLanjut(p.data.hasMore ? p.data.nextCursor : null);
      setRingkasan(p.data.ringkasan ?? null);
    })();
  }, [api, id]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p className="kp-tautan-kembali">
      <Link href="/pesanan" prefetch={false}>
        Kembali ke daftar pesanan
      </Link>
    </p>
  );

  if (galat?.status === 404) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader title="Data tidak ditemukan" titleId="judul-tidak-ditemukan" description="Halaman atau data ini tidak tersedia untuk akun Anda." />
        {kembali}
      </section>
    );
  }

  if (detail === null) {
    return (
      <section aria-labelledby="judul-peserta-pesanan" className="kp-halaman">
        <PageHeader title="Peserta pesanan" titleId="judul-peserta-pesanan" />
        {galat === null ? <Skeleton lines={4} /> : <Alert variant="danger" title="Peserta pesanan tidak dapat dimuat">{galat.pesan}</Alert>}
        {kembali}
      </section>
    );
  }

  /** Panggilan daftar peserta; tanpa saringan memakai bentuk panggilan lama (`peserta(id)` / `peserta(id, cursor)`). */
  const ambil = (s: SaringanUndangan | null, cursor?: string): Promise<Hasil<HalamanPesertaPesanan>> => {
    if (s !== null) return api.peserta(id, cursor, s);
    return cursor === undefined ? api.peserta(id) : api.peserta(id, cursor);
  };

  const pasangHalaman = (h: HalamanPesertaPesanan, tambah: boolean) => {
    // Peserta yang dihapus di tengah penelusuran muncul lagi tanpa nama; yang lama dibuang (TD-2321).
    setButir((b) => (tambah ? gabungHalaman(b ?? [], h.items, (p) => p.corporate_participant_id) : h.items));
    setLanjut(h.hasMore ? h.nextCursor : null);
    if (h.ringkasan !== undefined) setRingkasan(h.ringkasan);
  };

  const muatLagi = async () => {
    if (lanjut === null || memuat || menyaring) return;
    setMemuat(true);
    const nomor = permintaan.current;
    const h = await ambil(saringan, lanjut);
    setMemuat(false);
    if (nomor !== permintaan.current) return;
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    pasangHalaman(h.data, true);
  };

  const gantiSaringan = async (s: SaringanUndangan | null) => {
    if (s === saringan) return;
    permintaan.current += 1;
    const nomor = permintaan.current;
    setSaringan(s);
    setMenyaring(true);
    setTerkirim(null);
    setGalatUndangan(null);
    const h = await ambil(s);
    if (nomor !== permintaan.current) return;
    setMenyaring(false);
    if (!h.ok) {
      setGalat(h);
      setButir([]);
      setLanjut(null);
      return;
    }
    setGalat(null);
    pasangHalaman(h.data, false);
  };

  const kirimUlang = async (p: Peserta) => {
    if (mengirim !== null) return;
    setMengirim(p.corporate_participant_id);
    setTerkirim(null);
    setGalatUndangan(null);
    const h = await api.kirimUlangUndangan(id, p.corporate_participant_id);
    setMengirim(null);
    if (!h.ok) {
      if (adalahGalatAkses(h)) {
        setGalat(h);
        return;
      }
      setGalatUndangan(h);
      return;
    }
    setButir((b) =>
      (b ?? []).map((x) => (x.corporate_participant_id === p.corporate_participant_id ? { ...x, invitation: h.data } : x)),
    );
    setRingkasan((r) => (r === null ? r : geserRingkasan(r, p.invitation.status, h.data.status)));
    setTerkirim({ nama: p.full_name ?? TEKS_PESERTA_TIDAK_TERDAFTAR, ulang: p.invitation.status !== "not_sent" });
  };

  const status = labelStatusPesanan(detail.status);
  const pilihan = teksPilihanPeserta(detail);
  return (
    <section aria-labelledby="judul-peserta-pesanan" className="kp-halaman">
      <PageHeader
        title={detail.service_name}
        titleId="judul-peserta-pesanan"
        badge={
          <p className="kp-baris-status">
            <span className="rs-sr-only">Status pesanan:</span>
            <Badge tone={status.tone}>{status.label}</Badge>
          </p>
        }
      />
      <TabPesanan id={detail.corporate_order_id} aktif="peserta" />
      <section aria-labelledby="judul-daftar-peserta-pesanan" className="kp-panel">
        <h2 id="judul-daftar-peserta-pesanan">Peserta ({teksJumlahPeserta(detail.participant_count)})</h2>
        {pilihan === null ? null : <p className="kp-catatan">{pilihan}. Daftar ini dibekukan saat pesanan dikonfirmasi.</p>}
        <p className="kp-catatan">
          Undangan dikirim ke email peserta setelah pesanan lunas. Peserta menautkan akun Ruang Sehat miliknya sendiri;
          Anda hanya melihat status undangan.
        </p>
        {galat === null ? null : <Alert variant="danger" title="Peserta pesanan tidak dapat dimuat">{galat.pesan}</Alert>}
        {galatUndangan === null ? null : (
          <Alert variant="danger" title="Undangan tidak dapat dikirim">
            {galatUndangan.pesan}
          </Alert>
        )}
        {terkirim === null ? null : (
          <Alert variant="success" title="Undangan sedang dikirim">
            Undangan untuk {terkirim.nama} segera dikirim ke email peserta.
            {terkirim.ulang ? " Tautan undangan sebelumnya tidak berlaku lagi." : null}
          </Alert>
        )}
        {ringkasan === null || ringkasan.total === 0 ? null : (
          <SaringUndangan
            ringkasan={ringkasan}
            aktif={saringan}
            ganti={(s) => {
              void gantiSaringan(s);
            }}
          />
        )}
        {menyaring ? <Skeleton lines={4} /> : null}
        {!menyaring && butir !== null && butir.length === 0 && saringan === null ? (
          <EmptyState
            title="Belum ada daftar peserta"
            headingLevel={3}
            icon="group"
            description="Pesanan ini dibuat sebelum peserta dipilih lewat grup, sehingga tidak memiliki daftar peserta."
          />
        ) : null}
        {!menyaring && butir !== null && butir.length === 0 && saringan !== null && galat === null ? (
          <EmptyState
            title={saringan === "needs_action" ? "Tidak ada yang perlu ditindaklanjuti" : `Tidak ada peserta berstatus ${labelSaringan(saringan)}`}
            headingLevel={3}
            icon={saringan === "needs_action" ? "check" : "search"}
            description={
              saringan === "needs_action"
                ? "Tidak ada undangan yang gagal kirim atau kedaluwarsa di pesanan ini."
                : "Status undangan peserta dapat berubah. Lihat semua peserta untuk status terbaru."
            }
            action={
              <Button
                variant="secondary"
                onClick={() => {
                  void gantiSaringan(null);
                }}
              >
                Tampilkan semua peserta
              </Button>
            }
          />
        ) : null}
        {!menyaring && butir !== null && butir.length > 0 ? (
          <>
            {/* Ponsel (<600 px, KEPUTUSAN-1882): kolom Nama dan Undangan (beserta tombol kirim ulang); email, nomor HP, dan
                nomor induk berlabel di bawah nama, tanpa gulir menyamping. */}
            <DataTable caption="Peserta pesanan" className="rs-tabel-ringkas kp-tabel-ringkas">
              <thead>
                <tr>
                  <th scope="col">Nama</th>
                  <th scope="col">Undangan</th>
                  <th scope="col" className="rs-kol-lebar">
                    Email
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Nomor HP
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Nomor induk karyawan
                  </th>
                </tr>
              </thead>
              <tbody>
                {butir.map((p) => {
                  const u = labelStatusUndangan(p.invitation.status);
                  // Peserta tidak lagi terdaftar (KEPUTUSAN-3106): server tidak mengirim nama, kontak, dan nomor induknya;
                  // layar juga tidak menampilkan sisa nilai apa pun, keterangan, atau aksi undangan di baris itu.
                  const terdaftar = p.registered && p.full_name !== null;
                  const ket = terdaftar ? keteranganUndangan(p.invitation, detail.status) : null;
                  const email = terdaftar ? (p.email_masked ?? null) : null;
                  const hp = terdaftar ? (p.phone_masked ?? null) : null;
                  const nomorInduk = terdaftar ? (p.employee_number ?? null) : null;
                  return (
                    <tr key={p.corporate_participant_id}>
                      <th scope="row">
                        {terdaftar ? <span>{p.full_name}</span> : <span className="kp-tanpa-nilai">{TEKS_PESERTA_TIDAK_TERDAFTAR}</span>}
                        <dl className="rs-ringkas-ponsel">
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Email</dt>
                            <dd>{email ?? "-"}</dd>
                          </div>
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Nomor HP</dt>
                            <dd>{hp ?? "-"}</dd>
                          </div>
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Nomor induk</dt>
                            <dd>{nomorInduk ?? "-"}</dd>
                          </div>
                        </dl>
                      </th>
                      <td>
                        <div className="kp-undangan">
                          <Badge tone={u.tone}>{u.label}</Badge>
                          {ket === null ? null : <span className="kp-undangan__ket">{ket}</span>}
                          {terdaftar && p.invitation.resend_available ? (
                            <Button
                              variant="text"
                              className="kp-undangan__aksi"
                              loading={mengirim === p.corporate_participant_id}
                              disabled={mengirim !== null && mengirim !== p.corporate_participant_id}
                              aria-label={`${teksTombolUndangan(p.invitation)} untuk ${p.full_name ?? ""}`}
                              onClick={() => void kirimUlang(p)}
                            >
                              {teksTombolUndangan(p.invitation)}
                            </Button>
                          ) : null}
                        </div>
                      </td>
                      <td className="rs-kol-lebar">{email ?? <span className="kp-tanpa-nilai">-</span>}</td>
                      <td className="rs-kol-lebar">{hp ?? <span className="kp-tanpa-nilai">-</span>}</td>
                      <td className="rs-kol-lebar">{nomorInduk ?? <span className="kp-tanpa-nilai">-</span>}</td>
                    </tr>
                  );
                })}
              </tbody>
            </DataTable>
            <div className="kp-wizard__kaki-tabel">
              <span aria-live="polite">
                Menampilkan {angka(butir.length)} dari{" "}
                <strong>{angka(ringkasan === null ? detail.participant_count : jumlahSaringan(ringkasan, saringan))}</strong> peserta
                {saringan === null ? null : ` · ${labelSaringan(saringan)}`}
              </span>
              {lanjut === null ? null : (
                <Button variant="text" loading={memuat} onClick={() => void muatLagi()}>
                  Tampilkan lebih banyak
                </Button>
              )}
            </div>
          </>
        ) : null}
      </section>
      {kembali}
    </section>
  );
}
