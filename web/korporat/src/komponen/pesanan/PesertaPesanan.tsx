"use client";

import { Alert, Badge, Button, DataTable, EmptyState, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import {
  buatKlienPesanan,
  type DetailPesanan,
  type Gagal,
  type KlienPesanan,
  type PesertaPesanan as Peserta,
} from "../../lib/pesanan/klien.ts";
import { labelStatusPesanan, teksJumlahPeserta } from "../../lib/pesanan/model.ts";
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

/**
 * Tab Peserta detail pesanan (KR-26, US-1906 AC2, CR-051 §6.3): daftar peserta yang dibekukan saat konfirmasi, urut nama,
 * kontak tersamar (KEPUTUSAN-1422), beserta pilihan grup saat konfirmasi. Perubahan data atau anggota grup sesudah
 * konfirmasi tidak mengubah daftar ini. Pesanan perusahaan lain tampil sama dengan yang tidak ada (KU-03). Pesanan
 * sebelum CR-051 tidak punya daftar peserta (KEPUTUSAN-1427): tampil kosong dengan penjelasan.
 */
export function PesertaPesanan({ csrfToken, id, klien, arahkan }: PesertaPesananProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [detail, setDetail] = useState<DetailPesanan | null>(null);
  const [butir, setButir] = useState<readonly Peserta[] | null>(null);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);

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

  const muatLagi = async () => {
    if (lanjut === null || memuat) return;
    setMemuat(true);
    const h = await api.peserta(id, lanjut);
    setMemuat(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setButir((b) => [...(b ?? []), ...h.data.items]);
    setLanjut(h.data.hasMore ? h.data.nextCursor : null);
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
        {galat === null ? null : <Alert variant="danger" title="Peserta pesanan tidak dapat dimuat">{galat.pesan}</Alert>}
        {butir !== null && butir.length === 0 ? (
          <EmptyState
            title="Belum ada daftar peserta"
            headingLevel={3}
            icon="group"
            description="Pesanan ini dibuat sebelum peserta dipilih lewat grup, sehingga tidak memiliki daftar peserta."
          />
        ) : null}
        {butir !== null && butir.length > 0 ? (
          <>
            <DataTable caption="Peserta pesanan">
              <thead>
                <tr>
                  <th scope="col">Nama</th>
                  <th scope="col">Email</th>
                  <th scope="col">Nomor HP</th>
                  <th scope="col">Nomor induk karyawan</th>
                </tr>
              </thead>
              <tbody>
                {butir.map((p) => (
                  <tr key={p.corporate_participant_id}>
                    <th scope="row">{p.full_name}</th>
                    <td>{p.email_masked ?? <span className="kp-tanpa-nilai">-</span>}</td>
                    <td>{p.phone_masked ?? <span className="kp-tanpa-nilai">-</span>}</td>
                    <td>{p.employee_number ?? <span className="kp-tanpa-nilai">-</span>}</td>
                  </tr>
                ))}
              </tbody>
            </DataTable>
            <div className="kp-wizard__kaki-tabel">
              <span>
                Menampilkan {butir.length} dari <strong>{detail.participant_count}</strong> peserta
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
