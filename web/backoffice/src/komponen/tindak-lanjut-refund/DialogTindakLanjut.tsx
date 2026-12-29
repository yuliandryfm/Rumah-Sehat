"use client";

import { RC } from "@rs/api-client";
import { Alert, Button, Dialog, TextField } from "@rs/ui";
import { useRef, useState } from "react";
import {
  galatIsian,
  type Gagal,
  type HasilKewajiban,
  type HasilRefund,
  type KewajibanRekanan,
  type KlienTindakLanjut,
  type RefundTindakLanjut,
} from "../../lib/tindak-lanjut-refund/klien.ts";
import { BATAS_RUJUKAN, formatRupiah, periksaRujukan } from "../../lib/tindak-lanjut-refund/model.ts";
import { PesanGalat } from "../PesanGalat.tsx";

/** Kode yang berarti data di daftar sudah usang: daftar dimuat ulang di belakang dialog. */
const KODE_DATA_BERUBAH: readonly (string | null)[] = [RC.konflikStatus, RC.refundSudahDikirimPenyedia, RC.tidakDitemukan];

function judulGalat(g: Gagal, bawaan: string): string {
  if (g.kode === RC.refundSudahDikirimPenyedia) return "Refund sudah dikirim ke payment gateway";
  if (g.kode === RC.konflikStatus) return "Status sudah berubah";
  return bawaan;
}

export interface DialogKirimUlangProps {
  readonly refund: RefundTindakLanjut;
  readonly klien: KlienTindakLanjut;
  readonly onSelesai: (hasil: HasilRefund) => void;
  /** Data di daftar sudah usang (status berubah, tidak ditemukan): daftar dimuat ulang. */
  readonly onBerubah: () => void;
  readonly onBatal: () => void;
}

/**
 * Konfirmasi proses ulang refund Gagal (AB-32, US-808 AC2): refund kembali Diproses dan dikirim lagi ke payment gateway
 * memakai kunci idempotensi yang sama (kiriman ulang tidak membuat refund kedua).
 */
export function DialogKirimUlang({ refund, klien, onSelesai, onBerubah, onBatal }: DialogKirimUlangProps) {
  const [kirim, setKirim] = useState(false);
  const [galat, setGalat] = useState<Gagal | null>(null);

  const jalankan = async (): Promise<void> => {
    if (kirim) return;
    setKirim(true);
    setGalat(null);
    const h = await klien.kirimUlang(refund.refund_id);
    setKirim(false);
    if (h.ok) {
      onSelesai(h.data);
      return;
    }
    setGalat(h);
    if (KODE_DATA_BERUBAH.includes(h.kode)) onBerubah();
  };

  return (
    <Dialog
      open
      role="alertdialog"
      title={`Kirim ulang refund ${refund.order.order_number}?`}
      description={
        <>
          Refund {formatRupiah(refund.amount_idr)} kembali berstatus Diproses dan dikirim lagi ke payment gateway. Payment gateway menerima permintaan yang
          sama, jadi pasien tidak menerima refund dua kali.
        </>
      }
      onClose={onBatal}
      dismissible={!kirim}
      actions={
        <>
          <Button variant="secondary" onClick={onBatal} disabled={kirim}>
            Batal
          </Button>
          <Button loading={kirim} loadingLabel="Mengirim..." onClick={() => void jalankan()}>
            Kirim ulang
          </Button>
        </>
      }
    >
      {galat === null ? null : (
        <Alert variant="danger" title={judulGalat(galat, "Refund belum dikirim ulang")}>
          <PesanGalat galat={galat} />
        </Alert>
      )}
    </Dialog>
  );
}

export interface DialogTransferManualProps {
  readonly refund: RefundTindakLanjut;
  readonly klien: KlienTindakLanjut;
  readonly onSelesai: (hasil: HasilRefund) => void;
  readonly onBerubah: () => void;
  readonly onBatal: () => void;
}

/**
 * Pencatatan transfer manual atas refund Perlu dicek yang belum pernah dikirim ke payment gateway (AB-35,
 * KEPUTUSAN-2029): Keuangan sudah mentransfer dana di luar aplikasi lalu mencatat nomor referensi transfernya. Nominal
 * terisi dan terkunci sebesar nominal refund (API menolak nominal lain). Rujukan yang menyerupai nomor rekening ditolak
 * di browser sebelum dikirim (ADR-005). Refund menjadi Berhasil dan pasien diberi tahu.
 */
export function DialogTransferManual({ refund, klien, onSelesai, onBerubah, onBatal }: DialogTransferManualProps) {
  const [rujukan, setRujukan] = useState("");
  const [galatRujukan, setGalatRujukan] = useState<string | undefined>(undefined);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [kirim, setKirim] = useState(false);
  const isian = useRef<HTMLElement | null>(null);

  const simpan = async (): Promise<void> => {
    if (kirim) return;
    const g = periksaRujukan(rujukan);
    setGalatRujukan(g ?? undefined);
    setGalat(null);
    if (g !== null) {
      isian.current?.focus();
      return;
    }
    setKirim(true);
    const h = await klien.catatTransfer(refund.refund_id, rujukan.trim(), refund.amount_idr);
    setKirim(false);
    if (h.ok) {
      onSelesai(h.data);
      return;
    }
    setGalatRujukan(galatIsian(h, "evidence_reference"));
    setGalat(h);
    if (KODE_DATA_BERUBAH.includes(h.kode)) onBerubah();
  };

  const galatNominal = galatIsian(galat, "transferred_amount_idr");

  return (
    <Dialog
      open
      title="Catat transfer manual"
      description={
        <>
          Refund {refund.order.order_number} · {refund.order.partner_name}. Catat hanya setelah dana sudah Anda transfer ke pasien di luar aplikasi. Refund
          menjadi Berhasil, pasien diberi tahu, dan catatan ini tidak dapat diubah.
        </>
      }
      onClose={onBatal}
      dismissible={!kirim}
      initialFocusRef={isian}
      actions={
        <>
          <Button variant="secondary" onClick={onBatal} disabled={kirim}>
            Batal
          </Button>
          <Button loading={kirim} loadingLabel="Menyimpan..." onClick={() => void simpan()}>
            Catat transfer
          </Button>
        </>
      }
    >
      <form
        className="bo-form"
        noValidate
        aria-label={`Transfer manual refund ${refund.order.order_number}`}
        onSubmit={(e) => {
          e.preventDefault();
          void simpan();
        }}
      >
        {galat === null || galat.isian.length > 0 ? null : (
          <Alert variant="danger" title={judulGalat(galat, "Transfer belum tercatat")}>
            <PesanGalat galat={galat} />
          </Alert>
        )}
        <TextField
          label="Nominal ditransfer"
          value={formatRupiah(refund.amount_idr)}
          readOnly
          hint="Sama dengan nominal refund dan tidak dapat diubah."
          {...(galatNominal === undefined ? {} : { error: galatNominal })}
        />
        <div
          ref={(el) => {
            isian.current = el?.querySelector("input") ?? null;
          }}
        >
          <TextField
            label="Nomor referensi transfer"
            value={rujukan}
            maxLength={BATAS_RUJUKAN}
            autoComplete="off"
            spellCheck={false}
            hint="Dari bukti transfer bank, misalnya TRF-270305-0042. Bukan nomor rekening."
            onChange={(e) => {
              setRujukan(e.target.value);
              setGalatRujukan(undefined);
            }}
            {...(galatRujukan === undefined ? {} : { error: galatRujukan })}
          />
        </div>
      </form>
    </Dialog>
  );
}

export interface DialogTandaiLunasProps {
  readonly kewajiban: KewajibanRekanan;
  readonly klien: KlienTindakLanjut;
  readonly onSelesai: (hasil: HasilKewajiban) => void;
  readonly onBerubah: () => void;
  readonly onBatal: () => void;
}

/**
 * Penandaan kewajiban pengembalian rekanan "Selesai" dengan rujukan bukti pelunasan (AB-35, US-808 AC5). Rujukan yang
 * menyerupai nomor rekening ditolak di browser sebelum dikirim (ADR-005).
 */
export function DialogTandaiLunas({ kewajiban, klien, onSelesai, onBerubah, onBatal }: DialogTandaiLunasProps) {
  const [rujukan, setRujukan] = useState("");
  const [galatRujukan, setGalatRujukan] = useState<string | undefined>(undefined);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [kirim, setKirim] = useState(false);
  const isian = useRef<HTMLElement | null>(null);

  const simpan = async (): Promise<void> => {
    if (kirim) return;
    const g = periksaRujukan(rujukan);
    setGalatRujukan(g ?? undefined);
    setGalat(null);
    if (g !== null) {
      isian.current?.focus();
      return;
    }
    setKirim(true);
    const h = await klien.tandaiLunas(kewajiban.partner_obligation_id, rujukan.trim());
    setKirim(false);
    if (h.ok) {
      onSelesai(h.data);
      return;
    }
    setGalatRujukan(galatIsian(h, "evidence_reference"));
    setGalat(h);
    if (KODE_DATA_BERUBAH.includes(h.kode)) onBerubah();
  };

  return (
    <Dialog
      open
      title="Tandai kewajiban lunas"
      description={
        <>
          {kewajiban.order.partner_name} mengembalikan {formatRupiah(kewajiban.amount_idr)} untuk pesanan {kewajiban.order.order_number}. Tandai setelah dana
          dari rekanan diterima. Kewajiban menjadi Selesai dan catatan ini tidak dapat diubah.
        </>
      }
      onClose={onBatal}
      dismissible={!kirim}
      initialFocusRef={isian}
      actions={
        <>
          <Button variant="secondary" onClick={onBatal} disabled={kirim}>
            Batal
          </Button>
          <Button loading={kirim} loadingLabel="Menyimpan..." onClick={() => void simpan()}>
            Tandai lunas
          </Button>
        </>
      }
    >
      <form
        className="bo-form"
        noValidate
        aria-label={`Pelunasan kewajiban ${kewajiban.order.order_number}`}
        onSubmit={(e) => {
          e.preventDefault();
          void simpan();
        }}
      >
        {galat === null || galat.isian.length > 0 ? null : (
          <Alert variant="danger" title={judulGalat(galat, "Kewajiban belum ditandai lunas")}>
            <PesanGalat galat={galat} />
          </Alert>
        )}
        <div
          ref={(el) => {
            isian.current = el?.querySelector("input") ?? null;
          }}
        >
          <TextField
            label="Rujukan bukti pelunasan"
            value={rujukan}
            maxLength={BATAS_RUJUKAN}
            autoComplete="off"
            spellCheck={false}
            hint="Nomor referensi transfer dari rekanan, misalnya PLN-270310-0007. Bukan nomor rekening."
            onChange={(e) => {
              setRujukan(e.target.value);
              setGalatRujukan(undefined);
            }}
            {...(galatRujukan === undefined ? {} : { error: galatRujukan })}
          />
        </div>
      </form>
    </Dialog>
  );
}
