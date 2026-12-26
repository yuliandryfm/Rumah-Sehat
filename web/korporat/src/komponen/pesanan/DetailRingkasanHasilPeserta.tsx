"use client";

import { Alert, EmptyState, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import {
  KODE_RINGKASAN_HASIL_BELUM_TERSEDIA,
  buatKlienPesanan,
  type DetailRingkasanHasil,
  type Gagal,
  type KlienPesanan,
} from "../../lib/pesanan/klien.ts";
import { TEKS_PESERTA_TIDAK_TERDAFTAR, TEKS_RINGKASAN_TIDAK_TERSEDIA, labelKesimpulanHasil, ruteRingkasanHasilPesanan } from "../../lib/pesanan/model.ts";
import { TabPesanan } from "./TabPesanan.tsx";

export interface DetailRingkasanHasilPesertaProps {
  readonly csrfToken: string;
  /** ID pesanan dan peserta dari URL (tidak dipercaya; server menjawab 404 untuk ID tidak sah, tidak ada, atau milik perusahaan lain). */
  readonly id: string;
  readonly pesertaId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/**
 * Detail ringkasan satu peserta (US-1914 AC2, KR-39): kesimpulan kelaikan sebagai teks netral, tanpa warna, badge, atau
 * ikon yang menyiratkan penilaian kesehatan. Persetujuan dicek server pada setiap pembukaan; tanpa persetujuan aktif,
 * setelah ditarik, atau bila ringkasan belum ada, jawabannya sama ("Ringkasan tidak tersedia") sehingga HR tidak dapat
 * membedakan sebabnya. Tidak ada hasil lengkap, diagnosis, atau kontrol persetujuan (milik peserta). Data hanya di state
 * halaman: muat ulang selalu bertanya ke server (AC8). Peserta yang datanya sudah dihapus atau dianonimkan (URL lama)
 * tampil "Peserta tidak lagi terdaftar" tanpa nama dan nomor induk (KEPUTUSAN-3106; server tidak mengirim keduanya).
 */
export function DetailRingkasanHasilPeserta({ csrfToken, id, pesertaId, klien, arahkan }: DetailRingkasanHasilPesertaProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<DetailRingkasanHasil | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [belumTersedia, setBelumTersedia] = useState(false);

  useEffect(() => {
    void (async () => {
      const r = await api.ringkasanHasilPeserta(id, pesertaId);
      if (r.ok) {
        setData(r.data);
        return;
      }
      if (r.kode === KODE_RINGKASAN_HASIL_BELUM_TERSEDIA) setBelumTersedia(true);
      else setGalat(r);
    })();
  }, [api, id, pesertaId]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p className="kp-tautan-kembali">
      <Link href={ruteRingkasanHasilPesanan(id)} prefetch={false}>
        Kembali ke ringkasan hasil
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

  if (belumTersedia) {
    return (
      <section aria-labelledby="judul-detail-ringkasan" className="kp-halaman">
        <PageHeader title="Ringkasan hasil peserta" titleId="judul-detail-ringkasan" />
        <TabPesanan id={id} aktif="hasil" />
        <section aria-labelledby="judul-kesimpulan" className="kp-panel">
          <h2 id="judul-kesimpulan" className="rs-sr-only">
            Kesimpulan pemeriksaan
          </h2>
          <EmptyState
            title="Ringkasan hasil belum tersedia"
            headingLevel={3}
            icon="schedule"
            description="Ringkasan tampil di sini setelah pesanan terjadwal dan klinik pelaksana menyampaikan kesimpulan pemeriksaan."
          />
        </section>
        {kembali}
      </section>
    );
  }

  if (data === null) {
    return (
      <section aria-labelledby="judul-detail-ringkasan" className="kp-halaman">
        <PageHeader title="Ringkasan hasil peserta" titleId="judul-detail-ringkasan" />
        {galat === null ? <Skeleton lines={4} /> : <Alert variant="danger" title="Ringkasan hasil tidak dapat dimuat">{galat.pesan}</Alert>}
        {kembali}
      </section>
    );
  }

  if (!data.registered || data.full_name === null) {
    return (
      <section aria-labelledby="judul-detail-ringkasan" className="kp-halaman">
        <PageHeader
          title={TEKS_PESERTA_TIDAK_TERDAFTAR}
          titleId="judul-detail-ringkasan"
          description="Data peserta ini sudah dihapus, sehingga nama dan ringkasan hasilnya tidak lagi ditampilkan."
        />
        <TabPesanan id={id} aktif="hasil" />
        <section aria-labelledby="judul-kesimpulan" className="kp-panel">
          <h2 id="judul-kesimpulan" className="rs-sr-only">
            Kesimpulan pemeriksaan
          </h2>
          <EmptyState
            title={TEKS_RINGKASAN_TIDAK_TERSEDIA}
            headingLevel={3}
            icon="group"
            description="Peserta tetap tercatat di pesanan ini, tetapi datanya tidak lagi dapat ditampilkan kepada perusahaan."
          />
        </section>
        {kembali}
      </section>
    );
  }

  const ada = data.conclusion !== null && labelKesimpulanHasil(data.conclusion) !== TEKS_RINGKASAN_TIDAK_TERSEDIA;
  return (
    <section aria-labelledby="judul-detail-ringkasan" className="kp-halaman">
      <PageHeader title={data.full_name} titleId="judul-detail-ringkasan" description="Ringkasan hasil pemeriksaan peserta" />
      <TabPesanan id={id} aktif="hasil" />
      <section aria-labelledby="judul-kesimpulan" className="kp-panel">
        <h2 id="judul-kesimpulan">Kesimpulan pemeriksaan</h2>
        <dl className="kp-profil">
          <dt>Nama</dt>
          <dd className="kp-profil__utama">{data.full_name}</dd>
          <dt>Nomor induk karyawan</dt>
          <dd>{data.employee_number ?? <span className="kp-tanpa-nilai">-</span>}</dd>
          <dt>Kesimpulan</dt>
          <dd>
            {ada ? (
              <>
                <span className="kp-kesimpulan">{labelKesimpulanHasil(data.conclusion)}</span>
                <span className="kp-catatan kp-kesimpulan__ket">Dibagikan atas persetujuan peserta</span>
              </>
            ) : (
              <span className="kp-tanpa-nilai">{TEKS_RINGKASAN_TIDAK_TERSEDIA}</span>
            )}
          </dd>
        </dl>
        <p className="kp-catatan">
          Ringkasan berisi kesimpulan kelaikan dari dokter pemeriksa klinik pelaksana dan hanya tampil untuk peserta yang menyetujui
          berbagi di aplikasi pasien. Peserta yang belum menyetujui, sudah menarik persetujuan, atau belum memiliki ringkasan tampil
          sebagai &ldquo;{TEKS_RINGKASAN_TIDAK_TERSEDIA}&rdquo;. Hasil pemeriksaan lengkap tidak dibagikan kepada perusahaan.
        </p>
      </section>
      {kembali}
    </section>
  );
}
