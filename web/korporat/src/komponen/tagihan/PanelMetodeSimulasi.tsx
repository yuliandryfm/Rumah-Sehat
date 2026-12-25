"use client";

import { Button } from "@rs/ui";
import { useState } from "react";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { kelompokDigit, nomorVaSimulasi } from "../../lib/tagihan/simulasi.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { JALUR_QR_SIMULASI, MODUL_QR_SIMULASI } from "./qr-simulasi.ts";

/** Nama merchant di QR tiruan; berlabel DEMO supaya tidak dikira merchant sungguhan. */
export const MERCHANT_SIMULASI = "Ruang Sehat (DEMO)";

interface Nominal {
  readonly jumlahIdr: number;
  readonly batas: string;
}

/** Nominal dan batas waktu: informasi utama yang dicari pembayar, tampil sama di setiap metode. */
export function RingkasNominal({ jumlahIdr, batas }: Nominal) {
  return (
    <dl className="kp-sim-nominal">
      <div>
        <dt>Total dibayar</dt>
        <dd className="kp-sim-nominal__jumlah">{formatRupiah(jumlahIdr)}</dd>
      </div>
      <div>
        <dt>Bayar sebelum</dt>
        <dd>{formatWib(batas)}</dd>
      </div>
    </dl>
  );
}

/**
 * QRIS SIMULASI: QR statis berisi teks demo (bukan payload QRIS), nama merchant DEMO, nominal, dan batas waktu. Judul
 * memakai nama metode pilihan HR (`method_display_name`, TD-1820).
 */
export function QrisSimulasi({ jumlahIdr, batas, namaMetode }: Nominal & { readonly namaMetode: string }) {
  const sisi = MODUL_QR_SIMULASI + 8;
  return (
    <section aria-labelledby="judul-metode-simulasi" className="kp-panel kp-sim-metode">
      <h2 id="judul-metode-simulasi">Bayar dengan {namaMetode}</h2>
      <RingkasNominal jumlahIdr={jumlahIdr} batas={batas} />
      <figure className="kp-sim-qr">
        <svg
          role="img"
          aria-label="Kode QR simulasi. Hanya berisi teks demo, tidak dapat dibayar."
          viewBox={`-4 -4 ${String(sisi)} ${String(sisi)}`}
          width="224"
          height="224"
          shapeRendering="crispEdges"
        >
          <rect x="-4" y="-4" width={sisi} height={sisi} fill="#ffffff" />
          <path d={JALUR_QR_SIMULASI} fill="#000000" />
        </svg>
        <figcaption>
          <strong>{MERCHANT_SIMULASI}</strong>
          <span>QR SIMULASI, tidak dapat dibayar dengan aplikasi sungguhan</span>
        </figcaption>
      </figure>
      <ol className="kp-sim-langkah">
        <li>Di pembayaran sungguhan, buka aplikasi pembayaran yang mendukung QRIS lalu pindai kode QR.</li>
        <li>Periksa nama merchant dan nominal, lalu konfirmasi pembayaran.</li>
        <li>Di demo ini, pilih hasil pembayaran di bawah sebagai pengganti pemindaian.</li>
      </ol>
    </section>
  );
}

type StatusSalin = "awal" | "disalin" | "gagal";

/**
 * Virtual account SIMULASI: nomor VA tiruan yang tetap per referensi dan langkah umum. Judul memakai nama metode yang
 * dipilih HR di daftar metode (`method_display_name`, TD-1741), bukan nama turunan kode metode DOKU.
 */
export function VaSimulasi({ jumlahIdr, batas, namaMetode, referensi }: Nominal & { readonly namaMetode: string; readonly referensi: string }) {
  const [salin, setSalin] = useState<StatusSalin>("awal");
  const nomor = nomorVaSimulasi(referensi);
  const salinNomor = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(nomor);
      setSalin("disalin");
    } catch {
      setSalin("gagal");
    }
  };
  return (
    <section aria-labelledby="judul-metode-simulasi" className="kp-panel kp-sim-metode">
      <h2 id="judul-metode-simulasi">Bayar dengan {namaMetode}</h2>
      <RingkasNominal jumlahIdr={jumlahIdr} batas={batas} />
      <div className="kp-sim-va">
        <p className="kp-sim-va__label" id="label-nomor-va">
          Nomor Virtual Account (SIMULASI)
        </p>
        <p className="kp-sim-va__nomor" aria-labelledby="label-nomor-va">
          {kelompokDigit(nomor)}
        </p>
        <div className="kp-sim-va__aksi">
          <Button variant="secondary" onClick={() => void salinNomor()}>
            Salin nomor VA
          </Button>
          <p role="status" className="kp-sim-va__status">
            {salin === "disalin" ? "Nomor VA disalin." : salin === "gagal" ? "Tidak dapat menyalin otomatis. Salin nomor secara manual." : ""}
          </p>
        </div>
        <p className="kp-sim-va__catatan">Nomor ini tiruan untuk demo dan tidak terdaftar di bank mana pun.</p>
      </div>
      <h3 className="kp-sim-subjudul">Cara bayar</h3>
      <ol className="kp-sim-langkah">
        <li>Buka m-banking, internet banking, atau ATM bank sesuai metode yang dipilih.</li>
        <li>Pilih menu transfer ke Virtual Account (nama menu dapat berbeda di setiap bank).</li>
        <li>Masukkan nomor Virtual Account di atas.</li>
        <li>Pastikan nominal {formatRupiah(jumlahIdr)}, lalu konfirmasi sebelum batas waktu.</li>
        <li>Di demo ini, pilih hasil pembayaran di bawah sebagai pengganti transfer.</li>
      </ol>
    </section>
  );
}
