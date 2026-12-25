"use client";

import { RC } from "@rs/api-client";
import { Alert, Button, RadioCard, RadioCardGroup, Skeleton } from "@rs/ui";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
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
  [RC.instruksiBayarAktif]: "Masih ada instruksi pembayaran aktif untuk invoice ini. Lanjutkan instruksi tersebut atau ganti metode pembayaran.",
  [RC.invoiceTidakDapatDibayar]: "Invoice ini tidak dapat dibayar.",
  [RC.biayaMetodeBerubah]: "Biaya metode pembayaran berubah. Periksa rincian terbaru lalu bayar lagi.",
  [RC.kunciIdempotensiDipakai]: "Permintaan pembayaran berubah. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]: "Tidak ada instruksi pembayaran aktif. Pilih metode lalu bayar lagi.",
  [RC.gatewayTimeout]: "Layanan pembayaran tidak menjawab tepat waktu. Tekan Bayar lagi; pembayaran tidak akan dibuat dua kali.",
  [RC.gatewayGagal]: "Layanan pembayaran sedang bermasalah. Coba lagi nanti.",
};

/** Ganti metode ditolak karena instruksi aktif sudah berubah sejak layar dimuat (tab atau perangkat lain). */
const PESAN_INSTRUKSI_BERUBAH =
  "Instruksi pembayaran invoice ini baru saja berubah, mungkin dari tab atau perangkat lain. Periksa instruksi terbaru di bawah.";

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
    case "cancelled":
      return "Dibatalkan karena metode pembayaran diganti";
  }
}

function kunciBawaan(): string {
  return crypto.randomUUID();
}

interface PilihMetodeProps {
  readonly legend: string;
  readonly nama: string;
  readonly pilihan: PilihanBayar;
  readonly terpilih: string | null;
  readonly pilih: (kode: string) => void;
  readonly memproses: boolean;
  readonly labelTombol: (m: MetodeBayar) => string;
  readonly bayar: (m: MetodeBayar) => void;
  /** Aksi kedua di samping tombol bayar (mis. Batal ganti metode). */
  readonly aksiLain?: ReactNode;
  /** Kode metode instruksi yang sedang aktif (ganti metode): kartunya ditandai "Metode saat ini". */
  readonly metodeSaatIni?: string;
}

/** Kartu metode, rincian biaya dari server, dan tombol bayar (dipakai untuk bayar pertama dan ganti metode). */
function PilihMetode({ legend, nama, pilihan, terpilih, pilih, memproses, labelTombol, bayar, aksiLain, metodeSaatIni }: PilihMetodeProps) {
  const metode = pilihan.methods.find((m) => m.method_code === terpilih) ?? null;
  return (
    <div className="kp-form kp-form-kolom">
      <RadioCardGroup legend={legend}>
        {pilihan.methods.map((m) => (
          <RadioCard
            key={m.method_code}
            name={nama}
            value={m.method_code}
            title={m.display_name}
            description={`${m.fee_idr === 0 ? "Tanpa biaya layanan pembayaran" : `Biaya layanan pembayaran ${formatRupiah(m.fee_idr)}`}${
              m.method_code === metodeSaatIni ? ". Metode saat ini" : ""
            }`}
            checked={terpilih === m.method_code}
            onChange={() => {
              pilih(m.method_code);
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
          <div className="kp-baris-aksi kp-kiri">
            <Button
              variant="primary"
              onClick={() => {
                bayar(metode);
              }}
              loading={memproses}
              loadingLabel="Membuat pembayaran..."
            >
              {labelTombol(metode)}
            </Button>
            {aksiLain}
          </div>
        </>
      )}
    </div>
  );
}

/**
 * Pembayaran invoice lewat payment gateway (CR-057 Paket 3, US-1921): pilih metode, rincian biaya (total invoice, biaya
 * layanan pembayaran, nominal dibayar) yang dihitung server dari tarif berlaku, tombol Bayar yang membuka halaman
 * pembayaran DOKU, dan status percobaan terakhir. Invoice baru Lunas setelah pembayaran dikonfirmasi payment gateway.
 * Tanpa angka tarif di klien: semua nominal dari server. Metode yang belum dapat dipakai tidak tampil (US-1921 AC8).
 *
 * Selama instruksi aktif dan invoice belum dibayar, HR dapat melanjutkan instruksi itu atau mengganti metode (owner
 * 2026-12-18): pilihan metode baru disertai peringatan agar membayar hanya lewat instruksi baru. Dana yang terlanjur
 * dibayarkan ke instruksi lama tetap melunasi invoice yang belum dibayar (instruksi baru lalu ditutup server); membayar
 * keduanya menjadi dana kedua untuk Keuangan (owner 2026-12-18, TD-756(d)). Permintaan menyebut ID percobaan aktif
 * sehingga server menolak bila instruksi sudah berubah dari tab lain (`3152`).
 */
export function PembayaranInvoice({ api, invoiceId, bukaHalamanBayar, buatKunci, galatAkses }: PembayaranInvoiceProps) {
  const [pilihan, setPilihan] = useState<PilihanBayar | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [terpilih, setTerpilih] = useState<string | null>(null);
  const [kunci, setKunci] = useState<string | null>(null);
  const [memproses, setMemproses] = useState(false);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pesanInfo, setPesanInfo] = useState<string | null>(null);
  const [ganti, setGanti] = useState(false);
  const judulGanti = useRef<HTMLHeadingElement>(null);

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

  useEffect(() => {
    if (ganti) judulGanti.current?.focus();
  }, [ganti]);

  const buka = (url: string): void => {
    if (bukaHalamanBayar === undefined) location.assign(url);
    else bukaHalamanBayar(url);
  };

  const selesai = async (h: Awaited<ReturnType<KlienTagihan["bayar"]>>, menggantikan: boolean): Promise<void> => {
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
    if (menggantikan && h.kode === RC.instruksiBayarAktif) {
      // Instruksi aktif bukan lagi yang dilihat HR: tampilkan yang terbaru, tanpa membatalkan apa pun.
      setGanti(false);
      setKunci(null);
      setGalat(null);
      setPesanInfo(PESAN_INSTRUKSI_BERUBAH);
      await muat();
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
      if (h.kode === RC.invoiceTidakDapatDibayar) setGanti(false);
      await muat();
    }
  };

  const bayar = async (metode: MetodeBayar, menggantikan?: string): Promise<void> => {
    // Kunci tetap selama HR mengulang setelah timeout (4001), supaya DOKU tidak membuat instruksi kedua.
    const k = kunci ?? (buatKunci ?? kunciBawaan)();
    setKunci(k);
    setMemproses(true);
    setGalat(null);
    setPesanInfo(null);
    const h = menggantikan === undefined ? await api.bayar(invoiceId, metode, k) : await api.bayar(invoiceId, metode, k, menggantikan);
    await selesai(h, menggantikan !== undefined);
  };

  const lanjutkan = async (): Promise<void> => {
    setMemproses(true);
    setGalat(null);
    setPesanInfo(null);
    await selesai(await api.lanjutkan(invoiceId), false);
  };

  const pilih = (kode: string): void => {
    setTerpilih(kode);
    setKunci(null);
    setGalat(null);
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
  const bisaGanti = aktif && pilihan.payable && pilihan.methods.length > 0;
  // Nama dari percobaan itu sendiri (tarif terkunci, TD-1821), bukan dari daftar metode yang ditawarkan sekarang.
  const namaMetode = percobaan === null ? null : percobaan.method_display_name;

  const mulaiGanti = (): void => {
    // Metode lain dipilih lebih dulu: HR yang mengganti biasanya ingin cara bayar yang berbeda.
    const lain = pilihan.methods.find((m) => m.method_code !== percobaan?.method_code) ?? pilihan.methods[0];
    setTerpilih(lain?.method_code ?? null);
    setKunci(null);
    setGalat(null);
    setPesanInfo(null);
    setGanti(true);
  };

  const batalGanti = (): void => {
    setGanti(false);
    setKunci(null);
    setGalat(null);
  };

  return (
    <section aria-labelledby="judul-bayar" className="kp-panel">
      <h2 id="judul-bayar">Pembayaran</h2>
      {percobaan === null ? null : (
        <dl className="kp-profil" aria-label="Pembayaran terakhir">
          <dt>Status pembayaran</dt>
          <dd>{labelStatusBayar(percobaan)}</dd>
          {aktif && namaMetode !== null ? (
            <>
              <dt>Metode</dt>
              <dd>{namaMetode}</dd>
            </>
          ) : null}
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
      {pesanInfo === null ? null : (
        <Alert variant="info" title="Instruksi pembayaran berubah">
          {pesanInfo}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Pembayaran belum dapat diproses">
          {pesanBayar(galat)}
        </Alert>
      )}
      {aktif && ganti && bisaGanti ? (
        <div className="kp-ganti-metode">
          <h3 id="judul-ganti-metode" ref={judulGanti} tabIndex={-1}>
            Ganti metode pembayaran
          </h3>
          <Alert variant="warning" title="Instruksi sebelumnya akan dibatalkan">
            Bayar hanya lewat instruksi baru. Bila Anda sudah terlanjur membayar instruksi lama, invoice tetap tercatat
            lunas; jangan membayar keduanya.
          </Alert>
          <PilihMetode
            legend="Metode pembayaran baru"
            nama="metode-bayar-baru"
            metodeSaatIni={percobaan.method_code}
            pilihan={pilihan}
            terpilih={terpilih}
            pilih={pilih}
            memproses={memproses}
            labelTombol={(m) => `Ganti dan bayar ${formatRupiah(m.amount_idr)}`}
            bayar={(m) => void bayar(m, percobaan.b2b_payment_attempt_id)}
            aksiLain={
              <Button variant="secondary" onClick={batalGanti} disabled={memproses}>
                Batal
              </Button>
            }
          />
        </div>
      ) : aktif ? (
        <>
          <p>
            Instruksi pembayaran masih aktif. Lanjutkan ke halaman pembayaran untuk menyelesaikannya
            {bisaGanti ? ", atau ganti metode bila ingin membayar dengan cara lain." : "."}
          </p>
          <div className="kp-baris-aksi kp-kiri">
            <Button variant="primary" onClick={() => void lanjutkan()} loading={memproses} loadingLabel="Membuka halaman pembayaran...">
              Lanjutkan pembayaran
            </Button>
            {bisaGanti ? (
              <Button variant="secondary" onClick={mulaiGanti} disabled={memproses}>
                Ganti metode pembayaran
              </Button>
            ) : null}
          </div>
        </>
      ) : !pilihan.payable ? null : pilihan.methods.length === 0 ? (
        <Alert variant="info" title="Pembayaran online belum tersedia">
          {/* CR-057 (ADR-036 butir 11, KEPUTUSAN-1881): transfer manual tidak dipakai untuk korporat, jadi tidak disarankan. */}
          Metode pembayaran untuk invoice ini belum tersedia. Coba lagi nanti, atau hubungi Layanan Pelanggan Ruang Sehat
          bila masih belum tersedia.
        </Alert>
      ) : (
        <PilihMetode
          legend="Metode pembayaran"
          nama="metode-bayar"
          pilihan={pilihan}
          terpilih={terpilih}
          pilih={pilih}
          memproses={memproses}
          labelTombol={(m) => `Bayar ${formatRupiah(m.amount_idr)}`}
          bayar={(m) => void bayar(m)}
        />
      )}
    </section>
  );
}
