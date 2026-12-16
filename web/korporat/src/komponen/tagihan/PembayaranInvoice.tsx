"use client";

import { RC } from "@rs/api-client";
import { Alert, Button, RadioCard, RadioCardGroup, Skeleton } from "@rs/ui";
import { useCallback, useEffect, useState } from "react";
import { formatRupiah } from "../../lib/katalog/model.ts";
import type { Gagal, KlienTagihan, MetodeBayar, PercobaanBayar, PilihanBayar } from "../../lib/tagihan/klien.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";

export interface PembayaranInvoiceProps {
  readonly api: KlienTagihan;
  /** ID invoice. */
  readonly invoiceId: string;
  /** Membuka halaman pembayaran DOKU (bawaan: `location.assign`). */
  readonly bukaHalamanBayar?: (url: string) => void;
  /** Pembuat kunci idempotensi (bawaan: `crypto.randomUUID`). Hanya untuk test. */
  readonly buatKunci?: () => string;
  /** Galat akses (401/403) diteruskan ke halaman induk. */
  readonly galatAkses: (g: Gagal) => void;
}

/** Teks per kode respons pembayaran (docs/05-response-codes.md); isi galat mentah tidak pernah ditampilkan. */
const PESAN_KODE_BAYAR: Readonly<Record<string, string>> = {
  [RC.metodeBayarTidakTersedia]: "Metode pembayaran ini tidak tersedia untuk invoice ini. Pilih metode lain.",
  [RC.pembayaranBelumSiap]: "Pembayaran belum dapat dibuat. Coba lagi nanti atau hubungi Layanan Pelanggan.",
  [RC.instruksiBayarAktif]: "Masih ada instruksi pembayaran aktif untuk invoice ini. Lanjutkan instruksi tersebut atau tunggu sampai berakhir.",
  [RC.invoiceTidakDapatDibayar]: "Invoice ini tidak dapat dibayar.",
  [RC.biayaMetodeBerubah]: "Biaya metode pembayaran berubah. Periksa rincian terbaru lalu bayar lagi.",
  [RC.kunciIdempotensiDipakai]: "Permintaan pembayaran berubah. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]: "Tidak ada instruksi pembayaran aktif. Pilih metode lalu bayar lagi.",
  [RC.gatewayTimeout]: "Layanan pembayaran tidak menjawab tepat waktu. Tekan Bayar lagi; pembayaran tidak akan dibuat dua kali.",
  [RC.gatewayGagal]: "Layanan pembayaran sedang bermasalah. Coba lagi nanti.",
};

function pesanBayar(g: Gagal): string {
  return (g.kode === null ? undefined : PESAN_KODE_BAYAR[g.kode]) ?? g.pesan;
}

/** Label status percobaan untuk HR (tanpa istilah teknis penyedia). */
export function labelStatusBayar(p: PercobaanBayar): string {
  switch (p.status) {
    case "created":
      return "Sedang dibuat";
    case "instruction_issued":
      return "Menunggu pembayaran";
    case "captured":
      return "Pembayaran diterima";
    case "expired":
      return "Batas waktu pembayaran habis";
    case "failed":
      return "Pembayaran tidak dapat dibuat";
  }
}

function kunciBawaan(): string {
  return crypto.randomUUID();
}

/**
 * Pembayaran invoice lewat payment gateway (CR-057 Paket 3, US-1921): pilih metode, rincian biaya (total invoice, biaya
 * layanan pembayaran, nominal dibayar) yang dihitung server dari tarif berlaku, tombol Bayar yang membuka halaman
 * pembayaran DOKU, dan status percobaan terakhir. Invoice baru Lunas setelah pembayaran dikonfirmasi payment gateway.
 * Tanpa angka tarif di klien: semua nominal dari server. Metode yang belum dapat dipakai tidak tampil (US-1921 AC8).
 */
export function PembayaranInvoice({ api, invoiceId, bukaHalamanBayar, buatKunci, galatAkses }: PembayaranInvoiceProps) {
  const [pilihan, setPilihan] = useState<PilihanBayar | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [terpilih, setTerpilih] = useState<string | null>(null);
  const [kunci, setKunci] = useState<string | null>(null);
  const [memproses, setMemproses] = useState(false);
  const [galat, setGalat] = useState<Gagal | null>(null);

  const muat = useCallback(async (): Promise<void> => {
    setGalatMuat(null);
    const h = await api.pilihanBayar(invoiceId);
    if (h.ok) {
      setPilihan(h.data);
      setTerpilih((t) => (t !== null && h.data.methods.some((m) => m.method_code === t) ? t : (h.data.methods[0]?.method_code ?? null)));
    } else if (h.status === 401 || h.status === 403) galatAkses(h);
    else setGalatMuat(h);
  }, [api, invoiceId, galatAkses]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const buka = (url: string): void => {
    if (bukaHalamanBayar === undefined) location.assign(url);
    else bukaHalamanBayar(url);
  };

  const selesai = async (h: Awaited<ReturnType<KlienTagihan["bayar"]>>): Promise<void> => {
    setMemproses(false);
    if (h.ok) {
      setKunci(null);
      buka(h.data.redirect_url);
      return;
    }
    if (h.status === 401 || h.status === 403) {
      galatAkses(h);
      return;
    }
    setGalat(h);
    // Biaya berubah atau metode tidak lagi tersedia: tampilkan rincian terbaru, kunci baru.
    if (
      h.kode === RC.biayaMetodeBerubah ||
      h.kode === RC.metodeBayarTidakTersedia ||
      h.kode === RC.instruksiBayarAktif ||
      h.kode === RC.invoiceTidakDapatDibayar
    ) {
      setKunci(null);
      await muat();
    }
  };

  const bayar = async (metode: MetodeBayar): Promise<void> => {
    // Kunci tetap selama HR mengulang setelah timeout (4001), supaya DOKU tidak membuat instruksi kedua.
    const k = kunci ?? (buatKunci ?? kunciBawaan)();
    setKunci(k);
    setMemproses(true);
    setGalat(null);
    await selesai(await api.bayar(invoiceId, metode, k));
  };

  const lanjutkan = async (): Promise<void> => {
    setMemproses(true);
    setGalat(null);
    await selesai(await api.lanjutkan(invoiceId));
  };

  if (pilihan === null) {
    return (
      <section aria-labelledby="judul-bayar" className="kp-panel">
        <h2 id="judul-bayar">Pembayaran</h2>
        {galatMuat === null ? (
          <Skeleton lines={3} />
        ) : (
          <Alert variant="danger" title="Pilihan pembayaran tidak dapat dimuat">
            {galatMuat.pesan}
          </Alert>
        )}
      </section>
    );
  }

  const percobaan = pilihan.attempt ?? null;
  const aktif = percobaan !== null && (percobaan.status === "instruction_issued" || percobaan.status === "created");
  const metode = pilihan.methods.find((m) => m.method_code === terpilih) ?? null;

  return (
    <section aria-labelledby="judul-bayar" className="kp-panel">
      <h2 id="judul-bayar">Pembayaran</h2>
      {percobaan === null ? null : (
        <dl className="kp-profil" aria-label="Pembayaran terakhir">
          <dt>Status pembayaran</dt>
          <dd>{labelStatusBayar(percobaan)}</dd>
          <dt>Nominal</dt>
          <dd>{formatRupiah(percobaan.amount_idr)}</dd>
          {aktif ? (
            <>
              <dt>Bayar sebelum</dt>
              <dd>{formatWib(percobaan.expires_at)}</dd>
            </>
          ) : null}
        </dl>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Pembayaran belum dapat diproses">
          {pesanBayar(galat)}
        </Alert>
      )}
      {aktif ? (
        <>
          <p>Instruksi pembayaran masih aktif. Lanjutkan ke halaman pembayaran untuk menyelesaikannya.</p>
          <Button variant="primary" onClick={() => void lanjutkan()} loading={memproses} loadingLabel="Membuka halaman pembayaran...">
            Lanjutkan pembayaran
          </Button>
        </>
      ) : !pilihan.payable ? null : pilihan.methods.length === 0 ? (
        <Alert variant="info" title="Pembayaran online belum tersedia">
          Invoice ini belum dapat dibayar online. Gunakan transfer ke rekening tujuan, atau coba lagi nanti.
        </Alert>
      ) : (
        <div className="kp-form kp-form-kolom">
          <RadioCardGroup legend="Metode pembayaran">
            {pilihan.methods.map((m) => (
              <RadioCard
                key={m.method_code}
                name="metode-bayar"
                value={m.method_code}
                title={m.display_name}
                description={m.fee_idr === 0 ? "Tanpa biaya layanan pembayaran" : `Biaya layanan pembayaran ${formatRupiah(m.fee_idr)}`}
                checked={terpilih === m.method_code}
                onChange={() => {
                  setTerpilih(m.method_code);
                  setKunci(null);
                  setGalat(null);
                }}
              />
            ))}
          </RadioCardGroup>
          {metode === null ? null : (
            <>
              <dl className="kp-profil" aria-label="Rincian pembayaran">
                <dt>Total invoice</dt>
                <dd>{formatRupiah(pilihan.invoice_amount_idr)}</dd>
                <dt>Biaya layanan pembayaran</dt>
                <dd>{formatRupiah(metode.fee_idr)}</dd>
                <dt>Total dibayar</dt>
                <dd>
                  <strong>{formatRupiah(metode.amount_idr)}</strong>
                </dd>
              </dl>
              <Button variant="primary" onClick={() => void bayar(metode)} loading={memproses} loadingLabel="Membuat pembayaran...">
                Bayar {formatRupiah(metode.amount_idr)}
              </Button>
            </>
          )}
        </div>
      )}
    </section>
  );
}
