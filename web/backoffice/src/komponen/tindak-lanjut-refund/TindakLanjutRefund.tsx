"use client";

import { Alert, Badge, Button, Card, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState } from "react";
import { buatKlienTindakLanjut, type Gagal, type HasilRefund, type KlienTindakLanjut, type RefundTindakLanjut } from "../../lib/tindak-lanjut-refund/klien.ts";
import {
  SARINGAN_REFUND,
  formatRupiah,
  labelAlasan,
  labelJenisPesanan,
  labelKasus,
  labelMetode,
  labelStatusKewajiban,
  labelStatusRefund,
  simulasi,
  type SaringanRefund,
} from "../../lib/tindak-lanjut-refund/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { DialogKirimUlang, DialogTransferManual } from "./DialogTindakLanjut.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface TindakLanjutRefundProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienTindakLanjut;
}

interface Aksi {
  readonly jenis: "ulang" | "manual";
  readonly refund: RefundTindakLanjut;
}

function ReferensiBayar({ r }: { readonly r: RefundTindakLanjut }) {
  return (
    <>
      <span className="bo-sel-ref">{r.gateway_order_ref}</span>
      {simulasi(r.gateway_provider) ? (
        <>
          {" "}
          <Badge tone="info">SIMULASI</Badge>
        </>
      ) : null}
    </>
  );
}

/** Kewajiban rekanan refund ini; `pendek` tanpa awalan (ringkasan ponsel sudah berlabel). */
function Kewajiban({ r, pendek = false }: { readonly r: RefundTindakLanjut; readonly pendek?: boolean }) {
  const k = r.partner_obligation;
  if (k === null || k === undefined) return null;
  return (
    <>
      {pendek ? "" : "Kewajiban rekanan "}
      {formatRupiah(k.amount_idr)} · {labelStatusKewajiban(k.status).label}
    </>
  );
}

/**
 * Tindak lanjut Keuangan atas refund pasien (TD-2060 di atas TD-1942; US-808 AC2, AC4; AB-32, AB-35): refund Gagal
 * diproses ulang, refund Perlu dicek yang belum pernah dikirim ke payment gateway dicatat sebagai transfer manual
 * dengan nomor referensi transfer. Paling lama di atas. Tanpa data pasien. Otorisasi di API Rust; halaman server hanya
 * menampilkan layar ini untuk sub-peran Keuangan.
 */
export function TindakLanjutRefund({ csrfToken, klien }: TindakLanjutRefundProps) {
  const api = useMemo(() => klien ?? buatKlienTindakLanjut(csrfToken), [klien, csrfToken]);
  const [saringan, setSaringan] = useState<SaringanRefund>("semua");
  const [item, setItem] = useState<readonly RefundTindakLanjut[] | null>(null);
  const [berikutnya, setBerikutnya] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memuatLagi, setMemuatLagi] = useState(false);
  const [aksi, setAksi] = useState<Aksi | null>(null);
  const [info, setInfo] = useState<string | null>(null);

  const muat = useCallback(
    async (s: SaringanRefund, diam = false) => {
      if (!diam) setItem(null);
      setGalat(null);
      const h = await api.daftarRefund(s === "semua" ? null : s, null);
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
    const h = await api.daftarRefund(saringan === "semua" ? null : saringan, berikutnya);
    setMemuatLagi(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setItem((lama) => [...(lama ?? []), ...h.data.item]);
    setBerikutnya(h.data.berikutnya);
  };

  const selesai = (a: Aksi, h: HasilRefund): void => {
    const nomor = a.refund.order.order_number;
    if (a.jenis === "ulang") {
      setInfo(
        h.replayed
          ? `Refund ${nomor} sudah dikirim ulang sebelumnya dan masih Diproses.`
          : `Refund ${nomor} dikirim ulang ke payment gateway dan kembali Diproses.`,
      );
    } else {
      setInfo(
        h.replayed
          ? `Transfer manual refund ${nomor} sudah tercatat sebelumnya dengan nomor referensi yang sama.`
          : `Transfer manual refund ${nomor} tercatat. Refund Berhasil dan pasien diberi tahu.`,
      );
    }
    setAksi(null);
    void muat(saringan, true);
  };

  const adaSimulasi = item?.some((r) => simulasi(r.gateway_provider)) ?? false;

  return (
    <Halaman
      judul="Tindak lanjut refund"
      remah={<span>Keuangan</span>}
      bantu="Refund pasien yang gagal dieksekusi atau perlu dicek. Kirim ulang refund Gagal. Refund Perlu dicek yang belum pernah dikirim ke payment gateway dicatat di sini setelah Anda mentransfer dananya di luar aplikasi. Paling lama di atas; waktu dalam WIB."
    >
      {info === null ? null : (
        <Alert variant="success" title="Tindak lanjut tersimpan">
          {info}
        </Alert>
      )}
      {adaSimulasi ? (
        <Alert variant="info" title="Mode simulasi">
          Server ini memakai DOKU simulasi untuk demo. Baris berlabel SIMULASI tidak menyangkut dana sungguhan.
        </Alert>
      ) : null}
      <div role="group" aria-label="Saringan status refund" className="bo-aksi bo-tab">
        {SARINGAN_REFUND.map((s) => (
          <Button
            key={s.kunci}
            variant={s.kunci === saringan ? "primary" : "secondary"}
            aria-pressed={s.kunci === saringan}
            onClick={() => {
              setInfo(null);
              setSaringan(s.kunci);
            }}
          >
            {s.label}
          </Button>
        ))}
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar refund gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat daftar refund" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Tidak ada refund yang perlu ditindaklanjuti</h2>
          <p>Refund yang gagal dieksekusi atau terlalu lama tanpa konfirmasi payment gateway akan tampil di sini.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah">
            <caption className="bo-sr">Refund yang perlu ditindaklanjuti, paling lama di atas</caption>
            <thead>
              <tr>
                <th scope="col" className="rs-kol-lebar">
                  Dibuat (WIB)
                </th>
                <th scope="col">Pesanan</th>
                <th scope="col" className="rs-kol-lebar">
                  Referensi pembayaran
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Nominal refund
                </th>
                <th scope="col">Status</th>
                <th scope="col">
                  <span className="bo-sr">Aksi</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {item.map((r) => {
                const s = labelStatusRefund(r.status);
                const alasan = labelAlasan(r.reason_code);
                const adaAksi = r.requeue_allowed || r.manual_transfer_allowed;
                const kewajiban = r.partner_obligation !== null && r.partner_obligation !== undefined;
                return (
                  <tr key={r.refund_id}>
                    <td className="bo-angka rs-kol-lebar">{formatWib(r.created_at)}</td>
                    <th scope="row" className="bo-sel-ref rs-sel-utama">
                      <span className="bo-nomor-pesanan">{r.order.order_number}</span>
                      <span className="bo-sub">
                        {labelJenisPesanan(r.order.order_kind)} · {r.order.partner_name}
                      </span>
                      <span className="bo-sub">{labelKasus(r.refund_case)}</span>
                      <RingkasPonsel
                        butir={[
                          { label: "Nominal", nilai: <strong className="bo-angka">{formatRupiah(r.amount_idr)}</strong> },
                          { label: "Dibuat", nilai: <span className="bo-angka">{formatWib(r.created_at)}</span> },
                          { label: "Referensi", nilai: <ReferensiBayar r={r} />, penuh: true },
                          ...(kewajiban ? [{ label: "Kewajiban rekanan", nilai: <Kewajiban r={r} pendek />, penuh: true }] : []),
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">
                      <ReferensiBayar r={r} />
                      <span className="bo-sub">
                        {labelMetode(r.payment_method_code)}
                        {r.gateway_transaction_ref === null || r.gateway_transaction_ref === undefined ? null : ` · ID transaksi ${r.gateway_transaction_ref}`}
                      </span>
                    </td>
                    <td className="bo-kanan rs-kol-lebar">
                      <strong className="bo-angka">{formatRupiah(r.amount_idr)}</strong>
                      {kewajiban ? (
                        <span className="bo-sub">
                          <Kewajiban r={r} />
                        </span>
                      ) : null}
                    </td>
                    <td className="rs-sel-status">
                      <Badge tone={s.tone}>{s.label}</Badge>
                      {alasan === null ? null : <span className="bo-sub">{alasan}</span>}
                      {r.status === "needs_review" && r.sent_to_provider ? <span className="bo-sub">Sudah dikirim ke payment gateway</span> : null}
                    </td>
                    <td className={adaAksi ? "bo-kanan rs-sel-aksi" : "bo-kanan rs-sel-aksi rs-kol-lebar"}>
                      {r.requeue_allowed ? (
                        <Button
                          className="bo-btn-kecil"
                          aria-label={`Kirim ulang refund ${r.order.order_number}`}
                          onClick={() => {
                            setInfo(null);
                            setAksi({ jenis: "ulang", refund: r });
                          }}
                        >
                          Kirim ulang
                        </Button>
                      ) : r.manual_transfer_allowed ? (
                        <Button
                          className="bo-btn-kecil"
                          aria-label={`Catat transfer manual refund ${r.order.order_number}`}
                          onClick={() => {
                            setInfo(null);
                            setAksi({ jenis: "manual", refund: r });
                          }}
                        >
                          Catat transfer manual
                        </Button>
                      ) : (
                        <span className="bo-sub">Tunggu status payment gateway</span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          <div className="bo-kaki-tabel">
            <span>
              {item.length}
              {berikutnya === null ? "" : "+"} refund &middot; nominal dalam rupiah
            </span>
            {berikutnya === null ? null : (
              <Button variant="secondary" onClick={() => void lanjut()} loading={memuatLagi} loadingLabel="Memuat...">
                Muat lebih banyak
              </Button>
            )}
          </div>
        </div>
      )}
      {aksi?.jenis === "ulang" ? (
        <DialogKirimUlang
          refund={aksi.refund}
          klien={api}
          onSelesai={(h) => {
            selesai(aksi, h);
          }}
          onBerubah={() => void muat(saringan, true)}
          onBatal={() => {
            setAksi(null);
          }}
        />
      ) : null}
      {aksi?.jenis === "manual" ? (
        <DialogTransferManual
          refund={aksi.refund}
          klien={api}
          onSelesai={(h) => {
            selesai(aksi, h);
          }}
          onBerubah={() => void muat(saringan, true)}
          onBatal={() => {
            setAksi(null);
          }}
        />
      ) : null}
    </Halaman>
  );
}
