"use client";

import { gabungHalaman } from "@rs/api-client";
import { Alert, Badge, Button, DataTable, Dialog, EmptyState, Icon, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { angka } from "../../lib/impor/model.ts";
import {
  KODE_RINGKASAN_HASIL_BELUM_TERSEDIA,
  buatKlienPesanan,
  type BerkasKehadiran,
  type DetailPesanan,
  type Gagal,
  type KlienPesanan,
  type PesertaRingkasanHasil,
} from "../../lib/pesanan/klien.ts";
import {
  TEKS_PESERTA_TIDAK_TERDAFTAR,
  TEKS_RINGKASAN_TIDAK_TERSEDIA,
  adaRingkasanHasil,
  labelKesimpulanHasil,
  labelStatusPesanan,
  ruteDetailRingkasanHasil,
} from "../../lib/pesanan/model.ts";
import { TabPesanan } from "./TabPesanan.tsx";

export interface RingkasanHasilPesananProps {
  readonly csrfToken: string;
  /** ID pesanan dari URL (tidak dipercaya; server menjawab 404 untuk ID tidak sah, tidak ada, atau milik perusahaan lain). */
  readonly id: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
  readonly simpan?: (berkas: BerkasKehadiran) => void;
}

/** Menyimpan berkas lewat URL Blob sementara (pola unduh rekap kehadiran). */
function simpanBawaan(berkas: BerkasKehadiran): void {
  const url = URL.createObjectURL(berkas.isi);
  const a = document.createElement("a");
  a.href = url;
  a.download = berkas.namaBerkas;
  a.rel = "noopener";
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => {
    URL.revokeObjectURL(url);
  }, 1_000);
}

/**
 * Tab Ringkasan hasil detail pesanan (US-1914, KR-39): kesimpulan kelaikan per peserta, HANYA untuk peserta yang
 * menyetujui berbagi di aplikasi pasien (default tidak berbagi, dapat ditarik kapan saja dan berlaku ke depan). Peserta
 * yang belum atau tidak lagi menyetujui, dan ringkasan yang belum ada, tampil sama: "Ringkasan tidak tersedia" (AC2).
 * Tanpa kontrol persetujuan (milik peserta), hasil lengkap, jumlah, persentase, grafik, atau warna penilaian kesehatan
 * (AC3, AC7). Data tidak disimpan di luar state halaman: muat ulang atau URL lama selalu bertanya ke server (AC8).
 * Peserta yang datanya sudah dihapus atau dianonimkan tampil "Peserta tidak lagi terdaftar" tanpa nama, nomor induk, atau
 * tautan detail (KEPUTUSAN-3106); server sendiri tidak mengirim nama dan nomor induknya.
 */
export function RingkasanHasilPesanan({ csrfToken, id, klien, arahkan, simpan }: RingkasanHasilPesananProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [detail, setDetail] = useState<DetailPesanan | null>(null);
  const [butir, setButir] = useState<readonly PesertaRingkasanHasil[]>([]);
  const [dimuat, setDimuat] = useState(false);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [belumTersedia, setBelumTersedia] = useState(false);
  const [memuat, setMemuat] = useState(false);
  const [dialogUnduh, setDialogUnduh] = useState(false);
  const [mengunduh, setMengunduh] = useState(false);
  const [galatUnduh, setGalatUnduh] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      const d = await api.detail(id);
      if (!d.ok) {
        setGalat(d);
        return;
      }
      setDetail(d.data);
      if (!adaRingkasanHasil(d.data.status)) {
        setBelumTersedia(true);
        return;
      }
      const r = await api.ringkasanHasil(id);
      if (!r.ok) {
        if (r.kode === KODE_RINGKASAN_HASIL_BELUM_TERSEDIA) setBelumTersedia(true);
        else setGalat(r);
        return;
      }
      setButir(r.data.items);
      setLanjut(r.data.has_more ? r.data.next_cursor : null);
      setDimuat(true);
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
      <section aria-labelledby="judul-ringkasan-hasil-pesanan" className="kp-halaman">
        <PageHeader title="Ringkasan hasil" titleId="judul-ringkasan-hasil-pesanan" />
        {galat === null ? <Skeleton lines={4} /> : <Alert variant="danger" title="Ringkasan hasil tidak dapat dimuat">{galat.pesan}</Alert>}
        {kembali}
      </section>
    );
  }

  const muatLagi = async () => {
    if (lanjut === null || memuat) return;
    setMemuat(true);
    const h = await api.ringkasanHasil(id, lanjut);
    setMemuat(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    // Peserta yang dihapus di tengah penelusuran muncul lagi tanpa nama; yang lama dibuang (TD-2321).
    setButir((b) => gabungHalaman(b, h.data.items, (p) => p.participant_id));
    setLanjut(h.data.has_more ? h.data.next_cursor : null);
  };

  const tutupDialog = () => {
    if (!mengunduh) setDialogUnduh(false);
  };

  const unduh = async () => {
    if (mengunduh) return;
    setMengunduh(true);
    setGalatUnduh(null);
    const h = await api.unduhRingkasanHasil(id);
    setMengunduh(false);
    setDialogUnduh(false);
    if (h.ok) (simpan ?? simpanBawaan)(h.data);
    else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatUnduh(h);
  };

  const status = labelStatusPesanan(detail.status);
  return (
    <section aria-labelledby="judul-ringkasan-hasil-pesanan" className="kp-halaman">
      <PageHeader
        title={detail.service_name}
        titleId="judul-ringkasan-hasil-pesanan"
        badge={
          <p className="kp-baris-status">
            <span className="rs-sr-only">Status pesanan:</span>
            <Badge tone={status.tone}>{status.label}</Badge>
          </p>
        }
      />
      <TabPesanan id={detail.corporate_order_id} aktif="hasil" />
      {belumTersedia ? (
        <section aria-labelledby="judul-ringkasan-hasil" className="kp-panel">
          <h2 id="judul-ringkasan-hasil" className="rs-sr-only">
            Ringkasan hasil peserta
          </h2>
          <EmptyState
            title="Ringkasan hasil belum tersedia"
            headingLevel={3}
            icon="schedule"
            description="Ringkasan tampil di sini setelah pesanan terjadwal dan klinik pelaksana menyampaikan kesimpulan pemeriksaan. Ringkasan hanya tampil untuk peserta yang menyetujui berbagi."
          />
        </section>
      ) : (
        <section aria-labelledby="judul-ringkasan-hasil" className="kp-panel">
          <div className="kp-panel__kepala">
            <h2 id="judul-ringkasan-hasil">Ringkasan hasil peserta</h2>
            {dimuat ? (
              <Button
                variant="secondary"
                onClick={() => {
                  setGalatUnduh(null);
                  setDialogUnduh(true);
                }}
              >
                <Icon name="download" />
                Unduh CSV
              </Button>
            ) : null}
          </div>
          <p className="kp-catatan">
            Ringkasan berisi kesimpulan kelaikan dari dokter pemeriksa klinik pelaksana dan hanya tampil untuk peserta yang menyetujui
            berbagi di aplikasi pasien. Peserta yang belum menyetujui, sudah menarik persetujuan, atau belum memiliki ringkasan tampil
            sebagai &ldquo;{TEKS_RINGKASAN_TIDAK_TERSEDIA}&rdquo;. Hasil pemeriksaan lengkap tidak dibagikan kepada perusahaan.
          </p>
          {galat === null ? null : <Alert variant="danger" title="Ringkasan hasil tidak dapat dimuat">{galat.pesan}</Alert>}
          {galatUnduh === null ? null : (
            <Alert variant="danger" title="Berkas tidak dapat diunduh">
              {galatUnduh.pesan}
            </Alert>
          )}
          {!dimuat ? (
            galat === null ? <Skeleton lines={4} /> : null
          ) : butir.length === 0 ? (
            <EmptyState
              title="Belum ada daftar peserta"
              headingLevel={3}
              icon="group"
              description="Pesanan ini dibuat sebelum peserta dipilih lewat grup, sehingga tidak memiliki daftar peserta."
            />
          ) : (
            <>
              {/* Ponsel (< 600 px): dua kolom (Nama, Ringkasan); nomor induk berlabel di bawah nama (pola TD-1020). */}
              <DataTable caption="Ringkasan hasil peserta" className="rs-tabel-ringkas kp-tabel-ringkas">
                <thead>
                  <tr>
                    <th scope="col">Nama</th>
                    <th scope="col" className="rs-kol-lebar">
                      Nomor induk karyawan
                    </th>
                    <th scope="col">Ringkasan</th>
                  </tr>
                </thead>
                <tbody>
                  {butir.map((p) => {
                    const terdaftar = p.registered && p.full_name !== null;
                    const adaKesimpulan = terdaftar && p.conclusion !== null;
                    return (
                      <tr key={p.participant_id}>
                        <th scope="row">
                          {!terdaftar ? (
                            <span className="kp-tanpa-nilai">{TEKS_PESERTA_TIDAK_TERDAFTAR}</span>
                          ) : adaKesimpulan ? (
                            <Link href={ruteDetailRingkasanHasil(id, p.participant_id)} prefetch={false} className="kp-tautan-tabel">
                              {p.full_name}
                            </Link>
                          ) : (
                            <span>{p.full_name}</span>
                          )}
                          <dl className="rs-ringkas-ponsel">
                            <div>
                              <dt>Nomor induk</dt>
                              <dd>{terdaftar ? (p.employee_number ?? "-") : "-"}</dd>
                            </div>
                          </dl>
                        </th>
                        <td className="rs-kol-lebar">{terdaftar && p.employee_number !== null ? p.employee_number : <span className="kp-tanpa-nilai">-</span>}</td>
                        <td>
                          {adaKesimpulan ? (
                            <>
                              <span className="kp-kesimpulan">{labelKesimpulanHasil(p.conclusion)}</span>
                              <span className="kp-catatan kp-kesimpulan__ket">Dibagikan atas persetujuan peserta</span>
                            </>
                          ) : (
                            <span className="kp-tanpa-nilai">{TEKS_RINGKASAN_TIDAK_TERSEDIA}</span>
                          )}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </DataTable>
              <div className="kp-wizard__kaki-tabel">
                <span>
                  Menampilkan <strong>{angka(butir.length)}</strong> peserta
                </span>
                {lanjut === null ? null : (
                  <Button variant="text" loading={memuat} onClick={() => void muatLagi()}>
                    Tampilkan lebih banyak
                  </Button>
                )}
              </div>
            </>
          )}
        </section>
      )}
      {kembali}
      <Dialog
        open={dialogUnduh}
        title="Unduh ringkasan hasil?"
        description="Berkas berisi nama, nomor induk karyawan, dan ringkasan peserta yang menyetujui berbagi saat ini."
        dismissible={!mengunduh}
        onClose={tutupDialog}
        actions={
          <>
            <Button variant="secondary" onClick={tutupDialog} disabled={mengunduh}>
              Batal
            </Button>
            <Button loading={mengunduh} loadingLabel="Menyiapkan berkas..." onClick={() => void unduh()}>
              Unduh CSV
            </Button>
          </>
        }
      >
        <p>Ringkasan yang sudah Anda unduh tidak ikut terhapus bila peserta menarik persetujuan.</p>
      </Dialog>
    </section>
  );
}
