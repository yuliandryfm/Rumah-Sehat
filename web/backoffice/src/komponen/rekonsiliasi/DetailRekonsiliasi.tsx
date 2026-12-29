"use client";

import { Alert, Badge, Card, Icon, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import {
  buatKlienRekonsiliasi,
  type DetailRekonsiliasi as Detail,
  type Gagal,
  type ItemRekonsiliasi,
  type KlienRekonsiliasi,
} from "../../lib/rekonsiliasi/klien.ts";
import { formatRupiah, formatSelisih, labelPemicu, labelPenyedia, labelStatus, labelTingkat, namaMetode, temuan } from "../../lib/rekonsiliasi/model.ts";
import { formatTanggal, formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman, UbinKaca } from "../Halaman.tsx";
import { BatasRekonsiliasi } from "./BatasRekonsiliasi.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailRekonsiliasiProps {
  readonly csrfToken: string;
  readonly putaranId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienRekonsiliasi;
}

function TabelTemuan({ judul, item, biaya }: { readonly judul: string; readonly item: readonly ItemRekonsiliasi[]; readonly biaya: boolean }) {
  return (
    <section aria-label={judul}>
      <h2>{judul}</h2>
      <div className="bo-tabel-bungkus">
        <table className="bo-tabel rs-tabel-ringkas bo-tabel-temuan">
          <caption className="bo-sr">{judul}</caption>
          <thead>
            <tr>
              <th scope="col">Tingkat</th>
              <th scope="col">Invoice dan perusahaan</th>
              <th scope="col" className="rs-kol-lebar">
                Temuan
              </th>
              {biaya ? (
                <>
                  <th scope="col" className="bo-kanan rs-kol-lebar">
                    Tarif terkunci
                  </th>
                  <th scope="col" className="bo-kanan rs-kol-lebar">
                    Biaya aktual
                  </th>
                  <th scope="col" className="bo-kanan rs-kol-lebar">
                    Selisih
                  </th>
                </>
              ) : (
                <>
                  <th scope="col" className="rs-kol-lebar">
                    Status di aplikasi
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Status payment gateway
                  </th>
                  <th scope="col" className="bo-kanan rs-kol-lebar">
                    Nominal
                  </th>
                </>
              )}
            </tr>
          </thead>
          <tbody>
            {item.map((i) => {
              const t = labelTingkat(i.severity);
              const f = temuan(i.finding);
              const tarif = i.locked_fee_idr === null || i.locked_fee_idr === undefined ? "-" : formatRupiah(i.locked_fee_idr);
              const aktual = i.actual_fee_idr === null || i.actual_fee_idr === undefined ? "Belum tersedia" : formatRupiah(i.actual_fee_idr);
              const selisih = i.fee_difference_idr === null || i.fee_difference_idr === undefined ? "-" : formatSelisih(i.fee_difference_idr);
              const dibayarLain = i.gateway_amount_idr === null || i.gateway_amount_idr === undefined || i.gateway_amount_idr === i.amount_idr ? null : i.gateway_amount_idr;
              return (
                <tr key={`${i.b2b_payment_attempt_id}-${i.check_kind}`}>
                  <td className="rs-sel-tingkat">
                    <Badge tone={t.tone}>{t.label}</Badge>
                  </td>
                  <th scope="row" className="rs-sel-utama">
                    {i.invoice_number}
                    <span className="bo-sub">{i.company_legal_name}</span>
                    <span className="bo-sub">
                      {namaMetode(i)} · {i.gateway_order_ref}
                    </span>
                    <RingkasPonsel
                      butir={[
                        {
                          label: "Temuan",
                          nilai: (
                            <>
                              <b>{f.judul}</b>. {f.arti}
                            </>
                          ),
                          penuh: true,
                        },
                        ...(biaya
                          ? [
                              { label: "Tarif terkunci", nilai: <span className="bo-angka">{tarif}</span> },
                              { label: "Biaya aktual", nilai: <span className="bo-angka">{aktual}</span> },
                              { label: "Selisih", nilai: <span className="bo-angka">{selisih}</span> },
                            ]
                          : [
                              { label: "Status di aplikasi", nilai: labelStatus(i.attempt_status), penuh: true },
                              { label: "Status payment gateway", nilai: labelStatus(i.gateway_status), penuh: true },
                              {
                                label: "Nominal",
                                nilai: (
                                  <span className="bo-angka">
                                    {formatRupiah(i.amount_idr)}
                                    {dibayarLain === null ? "" : ` (dibayar ${formatRupiah(dibayarLain)})`}
                                  </span>
                                ),
                                penuh: true,
                              },
                            ]),
                      ]}
                    />
                  </th>
                  <td className="rs-kol-lebar">
                    <b>{f.judul}</b>
                    <span className="bo-sub">{f.arti}</span>
                  </td>
                  {biaya ? (
                    <>
                      <td className="bo-kanan bo-angka rs-kol-lebar">{tarif}</td>
                      <td className="bo-kanan bo-angka rs-kol-lebar">{aktual}</td>
                      <td className="bo-kanan bo-angka rs-kol-lebar">{selisih}</td>
                    </>
                  ) : (
                    <>
                      <td className="rs-kol-lebar">{labelStatus(i.attempt_status)}</td>
                      <td className="rs-kol-lebar">{labelStatus(i.gateway_status)}</td>
                      <td className="bo-kanan bo-angka rs-kol-lebar">
                        {formatRupiah(i.amount_idr)}
                        {dibayarLain === null ? null : <span className="bo-sub">Dibayar {formatRupiah(dibayarLain)}</span>}
                      </td>
                    </>
                  )}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </section>
  );
}

/**
 * Hasil satu putaran rekonsiliasi pembayaran korporat untuk Keuangan (US-1924 AC1, AC2, AC4): temuan cek status per
 * percobaan dan perbandingan biaya per pelunasan, tingkat tertinggi dulu. Selisih biaya hanya ditampilkan; tagihan HR
 * dan bagian klinik tidak berubah. Otorisasi di API Rust.
 */
export function DetailRekonsiliasi({ csrfToken, putaranId, klien }: DetailRekonsiliasiProps) {
  const api = useMemo(() => klien ?? buatKlienRekonsiliasi(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<Detail | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  useEffect(() => {
    void api.detail(putaranId).then((h) => {
      if (h.ok) setD(h.data);
      else setGalat(h);
    });
  }, [api, putaranId]);

  if (galat !== null) {
    return galat.status === 404 ? (
      <Halaman judul="Putaran tidak ditemukan">
        <p>Putaran rekonsiliasi ini tidak ada.</p>
        <Link className="rs-btn rs-btn--primary" href="/rekonsiliasi-pembayaran" prefetch={false}>
          Kembali ke rekonsiliasi
        </Link>
      </Halaman>
    ) : (
      <Alert variant="danger" title="Rekonsiliasi gagal dimuat">
        <PesanGalat galat={galat} />
      </Alert>
    );
  }
  if (d === null) return <Card loading aria-label="Memuat rekonsiliasi" />;

  const r = d.run;
  const penyedia = labelPenyedia(r.gateway_provider);
  const cek = d.items.filter((i) => i.check_kind === "status_check");
  const biaya = d.items.filter((i) => i.check_kind === "capture");
  const tinggi = d.items.filter((i) => i.severity === "high").length;

  return (
    <Halaman
      judul={`Rekonsiliasi ${formatTanggal(r.business_date)}`}
      remah={
        <>
          <Link href="/rekonsiliasi-pembayaran" prefetch={false}>
            Rekonsiliasi pembayaran
          </Link>
          <Icon name="chevron_right" size={16} />
          <span>{formatTanggal(r.business_date)}</span>
        </>
      }
      bantu={
        <>
          {labelPemicu(r.trigger_kind)} · {penyedia.label} · pelunasan {formatWib(r.period_start)} sampai {formatWib(r.period_end)} · selesai{" "}
          {formatWib(r.finished_at)}
        </>
      }
      sub={
        <div className="bo-penanda">
          {penyedia.simulasi ? <Badge tone="info">SIMULASI</Badge> : null}
          {r.truncated ? <Badge tone="warning">Sebagian</Badge> : null}
        </div>
      }
      bawah={
        <div className="bo-ubin-baris">
          <UbinKaca label="Percobaan dicek">{r.checked_attempt_count}</UbinKaca>
          <UbinKaca label="Pelunasan dibandingkan">{r.checked_capture_count}</UbinKaca>
          <UbinKaca label="Temuan tinggi · perlu dicek">{`${String(r.high_count)} · ${String(r.warning_count)}`}</UbinKaca>
        </div>
      }
    >
      {tinggi > 0 ? (
        <Alert variant="danger" title="Ada temuan tingkat tinggi">
          Dana yang ditemukan tanpa notifikasi, dana yang dikembalikan, atau dana yang belum dapat dicatat. Periksa setiap baris bertanda Tinggi di dasbor
          payment gateway.
        </Alert>
      ) : null}
      {r.truncated ? (
        <Alert variant="warning" title="Putaran ini belum memeriksa semuanya">
          Batas per putaran tercapai; sisanya diperiksa pada putaran berikutnya.
        </Alert>
      ) : null}
      <BatasRekonsiliasi jurnal={r.journal_matching_available} split={r.split_report_available} />
      {d.items.length === 0 ? (
        <Card>
          <h2>Tidak ada yang perlu dicocokkan</h2>
          <p>Tidak ada percobaan pembayaran yang belum final dan tidak ada pelunasan pada periode ini.</p>
        </Card>
      ) : (
        <>
          {cek.length === 0 ? null : <TabelTemuan judul="Cek status percobaan pembayaran" item={cek} biaya={false} />}
          {biaya.length === 0 ? null : <TabelTemuan judul="Biaya payment gateway per pelunasan" item={biaya} biaya />}
        </>
      )}
    </Halaman>
  );
}
