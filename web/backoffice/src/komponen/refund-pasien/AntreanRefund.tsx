"use client";

import { Alert, Badge, Button, Card } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState } from "react";
import { buatKlienRefund, type DanaRefund, type Gagal, type KlienRefund } from "../../lib/refund-pasien/klien.ts";
import {
  SARINGAN,
  formatRupiah,
  infoKasus,
  labelJenisPesanan,
  labelMetode,
  labelStatusPesanan,
  simulasi,
  type Saringan,
} from "../../lib/refund-pasien/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface AntreanRefundProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienRefund;
}

/**
 * Antrean Keuangan dana pasien yang perlu dikembalikan secara manual (TD-1205, KEPUTUSAN-2029): pembayaran ganda
 * (RF-12), dibayar setelah kedaluwarsa (RF-13), dan nominal berbeda (RF-14), terbaru dulu. Sampai mesin refund ada,
 * Keuangan mengembalikan seluruh dana yang diterima lewat dasbor payment gateway memakai referensi pembayaran; halaman
 * ini hanya membaca dan tidak mencatat penyelesaian. Tanpa data pasien. Otorisasi di API Rust.
 */
export function AntreanRefund({ csrfToken, klien }: AntreanRefundProps) {
  const api = useMemo(() => klien ?? buatKlienRefund(csrfToken), [klien, csrfToken]);
  const [saringan, setSaringan] = useState<Saringan>("semua");
  const [item, setItem] = useState<readonly DanaRefund[] | null>(null);
  const [berikutnya, setBerikutnya] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memuatLagi, setMemuatLagi] = useState(false);

  const muat = useCallback(
    async (s: Saringan) => {
      setItem(null);
      setGalat(null);
      const h = await api.daftar(s === "semua" ? null : s, null);
      if (h.ok) {
        setItem(h.data.item);
        setBerikutnya(h.data.berikutnya);
      } else setGalat(h);
    },
    [api],
  );

  useEffect(() => {
    void muat(saringan);
  }, [muat, saringan]);

  const lanjut = async (): Promise<void> => {
    if (berikutnya === null || memuatLagi) return;
    setMemuatLagi(true);
    const h = await api.daftar(saringan === "semua" ? null : saringan, berikutnya);
    setMemuatLagi(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setItem((lama) => [...(lama ?? []), ...h.data.item]);
    setBerikutnya(h.data.berikutnya);
  };

  const adaSimulasi = item?.some((d) => simulasi(d.gateway_provider)) ?? false;

  return (
    <Halaman
      judul="Refund pasien manual"
      remah={<span>Keuangan</span>}
      bantu="Dana pasien yang masuk tetapi tidak menjadi pembayaran pesanan. Kembalikan seluruh dana yang diterima lewat dasbor payment gateway memakai referensi pembayaran. Waktu dalam WIB."
    >
      <Alert variant="info" title="Penyelesaian belum dicatat di halaman ini">
        Refund otomatis belum tersedia. Sebelum mengembalikan dana, periksa di dasbor payment gateway bahwa dana dengan
        referensi itu belum dikembalikan, supaya pasien tidak menerima refund dua kali.
      </Alert>
      {adaSimulasi ? (
        <Alert variant="info" title="Mode simulasi">
          Server ini memakai DOKU simulasi untuk demo. Baris berlabel SIMULASI tidak menyangkut dana sungguhan.
        </Alert>
      ) : null}
      <div role="group" aria-label="Saringan kasus" className="bo-aksi bo-tab">
        {SARINGAN.map((s) => (
          <Button
            key={s.kunci}
            variant={s.kunci === saringan ? "primary" : "secondary"}
            aria-pressed={s.kunci === saringan}
            onClick={() => {
              setSaringan(s.kunci);
            }}
          >
            {s.label}
          </Button>
        ))}
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Antrean refund gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat antrean refund" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Tidak ada dana yang perlu dikembalikan</h2>
          <p>Dana dari pembayaran ganda, pembayaran setelah kedaluwarsa, atau nominal yang berbeda akan tampil di sini.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel bo-tabel--kartu bo-tabel--refund">
            <caption className="bo-sr">Dana pasien yang perlu dikembalikan, terbaru di atas</caption>
            <thead>
              <tr>
                <th scope="col">Dana diterima (WIB)</th>
                <th scope="col">Kasus</th>
                <th scope="col">Pesanan</th>
                <th scope="col">Referensi pembayaran</th>
                <th scope="col" className="bo-kanan">
                  Dikembalikan
                </th>
              </tr>
            </thead>
            <tbody>
              {item.map((d) => {
                const k = infoKasus(d.refund_case);
                const beda = d.amount_received_idr !== d.expected_amount_idr;
                return (
                  <tr key={d.payment_receipt_id}>
                    <td className="bo-sel-terima">{formatWib(d.received_at)}</td>
                    <td className="bo-sel-kasus">
                      <Badge tone={k.tone}>{k.label}</Badge>
                      <span className="bo-sub">
                        {k.rf} · {k.arti}
                      </span>
                    </td>
                    <th scope="row" className="bo-sel-pesanan">
                      <span className="bo-sel-ref">{d.order.order_number}</span>
                      <span className="bo-sub">
                        {labelJenisPesanan(d.order.order_kind)} · {d.order.partner_name}
                      </span>
                      <span className="bo-sub">Status pesanan: {labelStatusPesanan(d.order.status)}</span>
                    </th>
                    <td className="bo-sel-bayar">
                      <span className="bo-sel-ref">{d.gateway_order_ref}</span>
                      {simulasi(d.gateway_provider) ? (
                        <>
                          {" "}
                          <Badge tone="info">SIMULASI</Badge>
                        </>
                      ) : null}
                      <span className="bo-sub">
                        {labelMetode(d.payment_method_code)}
                        {d.gateway_transaction_ref === null || d.gateway_transaction_ref === undefined
                          ? null
                          : ` · ID transaksi ${d.gateway_transaction_ref}`}
                      </span>
                    </td>
                    <td className="bo-kanan bo-sel-jumlah">
                      <strong className="bo-angka">{formatRupiah(d.amount_received_idr)}</strong>
                      {beda ? <span className="bo-sub bo-angka">Tagihan {formatRupiah(d.expected_amount_idr)}</span> : null}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {berikutnya === null ? null : (
            <div className="bo-kaki-tabel">
              <Button variant="secondary" onClick={() => void lanjut()} loading={memuatLagi} loadingLabel="Memuat...">
                Muat lebih banyak
              </Button>
            </div>
          )}
        </div>
      )}
    </Halaman>
  );
}
