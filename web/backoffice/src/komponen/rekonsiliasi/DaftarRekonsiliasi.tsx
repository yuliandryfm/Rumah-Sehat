"use client";

import { Alert, Badge, Button, Card, Icon, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useMemo, useState } from "react";
import { buatKlienRekonsiliasi, type Gagal, type KlienRekonsiliasi, type PutaranRekonsiliasi } from "../../lib/rekonsiliasi/klien.ts";
import { labelPemicu, labelPenyedia, ringkasTingkat, ruteRekonsiliasi } from "../../lib/rekonsiliasi/model.ts";
import { formatTanggal, formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { BatasRekonsiliasi } from "./BatasRekonsiliasi.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarRekonsiliasiProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienRekonsiliasi;
  /** Hanya untuk test (navigasi ke detail sesudah Jalankan sekarang). */
  readonly buka?: (href: string) => void;
}

/**
 * Rekonsiliasi harian pembayaran korporat untuk Keuangan (US-1924 AC1, AC2, AC4): putaran job harian (kemarin WIB) dan
 * putaran yang dijalankan Keuangan, terbaru dulu, dengan jumlah temuan per tingkat. "Jalankan sekarang" memeriksa hari
 * ini lalu membuka hasilnya. Otorisasi di API Rust.
 */
export function DaftarRekonsiliasi({ csrfToken, klien, buka }: DaftarRekonsiliasiProps) {
  const api = useMemo(() => klien ?? buatKlienRekonsiliasi(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const [item, setItem] = useState<readonly PutaranRekonsiliasi[] | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const muat = useCallback(async () => {
    const h = await api.daftar();
    if (h.ok) {
      setItem(h.data);
      setGalat(null);
    } else setGalat(h);
  }, [api]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const jalankan = async (): Promise<void> => {
    if (sibuk) return;
    setSibuk(true);
    setGalatAksi(null);
    const h = await api.jalankan();
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    const href = ruteRekonsiliasi(h.data.run.reconciliation_run_id);
    if (buka === undefined) router.push(href);
    else buka(href);
  };

  const terakhir = item?.[0];
  const simulasi = item?.some((p) => labelPenyedia(p.gateway_provider).simulasi) ?? false;

  return (
    <Halaman
      judul="Rekonsiliasi pembayaran"
      remah={<span>Keuangan</span>}
      bantu="Pencocokan harian pembayaran invoice korporat lewat payment gateway. Job harian memeriksa kemarin (WIB) secara otomatis; Jalankan sekarang memeriksa hari ini sampai saat ini. Waktu dalam WIB."
      samping={
        <Button onClick={() => void jalankan()} loading={sibuk} loadingLabel="Memeriksa...">
          <Icon name="schedule" size={18} />
          Jalankan sekarang
        </Button>
      }
    >
      {galatAksi === null ? null : (
        <Alert variant={galatAksi.kode === null ? "danger" : "warning"} title="Rekonsiliasi tidak dijalankan">
          <PesanGalat galat={galatAksi} />
        </Alert>
      )}
      {simulasi ? (
        <Alert variant="info" title="Mode simulasi">
          Server ini memakai DOKU simulasi untuk demo. Putaran berlabel SIMULASI tidak menyangkut dana sungguhan.
        </Alert>
      ) : null}
      <BatasRekonsiliasi jurnal={terakhir?.journal_matching_available ?? false} split={terakhir?.split_report_available ?? false} />
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar rekonsiliasi gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat rekonsiliasi" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Belum ada putaran rekonsiliasi</h2>
          <p>Job harian mencatat putaran pertama setelah tengah malam WIB. Anda juga dapat menjalankannya sekarang.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah bo-tabel--lihat-kanan">
            <caption className="bo-sr">Putaran rekonsiliasi pembayaran korporat, terbaru di atas</caption>
            <thead>
              <tr>
                <th scope="col">Tanggal bisnis</th>
                <th scope="col" className="rs-kol-lebar">
                  Jenis
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Percobaan dicek
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Pelunasan dibandingkan
                </th>
                <th scope="col">Temuan</th>
                <th scope="col" className="rs-kol-lebar">
                  Selesai
                </th>
                <th scope="col">
                  <span className="bo-sr">Aksi</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {item.map((p) => {
                const t = ringkasTingkat(p.high_count, p.warning_count);
                const penyedia = labelPenyedia(p.gateway_provider);
                return (
                  <tr key={p.reconciliation_run_id}>
                    <th scope="row" className="rs-sel-utama">
                      <strong>{formatTanggal(p.business_date)}</strong>
                      <span className="bo-sub">{penyedia.label}</span>
                      <RingkasPonsel
                        butir={[
                          {
                            label: "Jenis",
                            nilai: penyedia.simulasi ? (
                              <>
                                {labelPemicu(p.trigger_kind)} <Badge tone="info">SIMULASI</Badge>
                              </>
                            ) : (
                              labelPemicu(p.trigger_kind)
                            ),
                            penuh: true,
                          },
                          { label: "Percobaan dicek", nilai: <span className="bo-angka">{p.checked_attempt_count}</span> },
                          { label: "Pelunasan dibandingkan", nilai: <span className="bo-angka">{p.checked_capture_count}</span> },
                          { label: "Selesai", nilai: formatWib(p.finished_at), penuh: true },
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">
                      {labelPemicu(p.trigger_kind)}
                      {penyedia.simulasi ? (
                        <span className="bo-sub">
                          <Badge tone="info">SIMULASI</Badge>
                        </span>
                      ) : null}
                    </td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">{p.checked_attempt_count}</td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">{p.checked_capture_count}</td>
                    <td className="rs-sel-status">
                      <Badge tone={t.tone} className="rs-badge--utuh">
                        {t.label}
                      </Badge>
                      {p.truncated ? <span className="bo-sub">Sebagian; sisanya putaran berikutnya</span> : null}
                    </td>
                    <td className="rs-kol-lebar">{formatWib(p.finished_at)}</td>
                    <td className="bo-kanan rs-sel-aksi">
                      <Link
                        className="bo-tautan-baris"
                        href={ruteRekonsiliasi(p.reconciliation_run_id)}
                        prefetch={false}
                        aria-label={`Buka putaran ${formatTanggal(p.business_date)}, ${labelPemicu(p.trigger_kind)}, selesai ${formatWib(p.finished_at)}`}
                      >
                        Lihat
                        <Icon name="chevron_right" size={16} />
                      </Link>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </Halaman>
  );
}
