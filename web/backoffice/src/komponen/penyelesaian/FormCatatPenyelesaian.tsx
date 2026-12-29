"use client";

import { Alert, Button, Icon, TextField } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useId, useMemo, useState } from "react";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { uraiRupiah } from "../../lib/mutasi/model.ts";
import { buatKlienPenyelesaian, type Gagal, type KlienPenyelesaian } from "../../lib/penyelesaian/klien.ts";
import { JENIS_KASUS, PIHAK_TERKAIT, periksaTeks, saranJenisKasus, type JenisKasus, type PihakTerkait } from "../../lib/penyelesaian/model.ts";
import { Halaman } from "../Halaman.tsx";
import { IsianBukti, IsianTeks } from "./bersama.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

/** Isian awal dari antrean kasus (query string halaman); semua opsional. */
export interface AwalCatatan {
  readonly kasus: string | null;
  readonly invoice: string | null;
  readonly nominal: number | null;
  readonly sebab: string | null;
}

export interface FormCatatPenyelesaianProps {
  readonly csrfToken: string;
  readonly awal: AwalCatatan;
  /** Hanya untuk test. */
  readonly klien?: KlienPenyelesaian;
  /** Hanya untuk test: dipanggil dengan ID catatan baru (bawaan: pindah ke detail). */
  readonly onTersimpan?: (id: string) => void;
}

type Isian = "case_kind" | "invoice_number" | "amount_idr" | "counterparty_kind" | "summary" | "bukti";

/**
 * Catat penyelesaian kasus khusus (US-1925 AC1): jenis kasus, invoice (opsional), nominal, pihak terkait, ringkasan,
 * dan bukti. Catatan menunggu persetujuan Keuangan lain (AC2). Validasi akhir di API Rust.
 */
export function FormCatatPenyelesaian({ csrfToken, awal, klien, onTersimpan }: FormCatatPenyelesaianProps) {
  const api = useMemo(() => klien ?? buatKlienPenyelesaian(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const idJenis = useId();
  const idPihak = useId();
  const [jenis, setJenis] = useState<JenisKasus | "">(awal.sebab === null ? "" : (saranJenisKasus(awal.sebab) ?? ""));
  const [invoice, setInvoice] = useState(awal.invoice ?? "");
  const [nominal, setNominal] = useState(awal.nominal === null ? "" : formatRupiah(awal.nominal).replace(/^Rp/, ""));
  const [pihak, setPihak] = useState<PihakTerkait | "">("");
  const [ringkasan, setRingkasan] = useState("");
  const [bukti, setBukti] = useState<File | null>(null);
  const [galatIsian, setGalatIsian] = useState<Partial<Record<Isian, string>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const periksa = (): Partial<Record<Isian, string>> => {
    const g: Partial<Record<Isian, string>> = {};
    if (jenis === "") g.case_kind = "Pilih jenis kasus.";
    const n = uraiRupiah(nominal);
    if (n === null || n <= 0) g.amount_idr = "Isi nominal Rupiah bulat tanpa sen, misalnya 1.100.000.";
    if (pihak === "") g.counterparty_kind = "Pilih pihak terkait.";
    const r = periksaTeks(ringkasan, "Tulis ringkasan penyelesaian di luar aplikasi.");
    if (r !== null) g.summary = r;
    if (bukti === null) g.bukti = "Pilih berkas bukti penyelesaian (PDF, JPG, atau PNG).";
    return g;
  };

  const kirim = async (): Promise<void> => {
    if (sibuk) return;
    const g = periksa();
    setGalatIsian(g);
    setGalat(null);
    const n = uraiRupiah(nominal);
    if (Object.keys(g).length > 0 || bukti === null || n === null || jenis === "" || pihak === "") return;
    setSibuk(true);
    const h = await api.catat(
      {
        case_kind: jenis,
        invoice_number: invoice.trim() === "" ? null : invoice.trim(),
        b2b_payment_receipt_id: awal.kasus,
        amount_idr: n,
        counterparty_kind: pihak,
        summary: ringkasan.trim(),
      },
      bukti,
    );
    setSibuk(false);
    if (!h.ok) {
      const dariServer: Partial<Record<Isian, string>> = {};
      for (const e of h.isian) {
        if (e.field in { case_kind: 1, invoice_number: 1, amount_idr: 1, counterparty_kind: 1, summary: 1 }) dariServer[e.field as Isian] ??= e.message;
        else if (e.field === "b2b_payment_receipt_id") dariServer.invoice_number ??= e.message;
        else if (e.field === "upload_slot_id" || e.field === "content_type" || e.field === "size_bytes") dariServer.bukti ??= e.message;
      }
      setGalatIsian(dariServer);
      setGalat(h);
      return;
    }
    if (onTersimpan !== undefined) onTersimpan(h.data.id);
    else router.push(`/penyelesaian-kasus/${h.data.id}?baru=1`);
  };

  return (
    <Halaman
      judul="Catat penyelesaian"
      remah={
        <>
          <Link href="/penyelesaian-kasus" prefetch={false}>
            Penyelesaian kasus
          </Link>
          <Icon name="chevron_right" size={16} />
          <span>Catat penyelesaian</span>
        </>
      }
    >
      <form
        className="bo-form-sempit bo-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void kirim();
        }}
      >
        {galat === null ? null : (
          <Alert variant="danger" title="Catatan belum tersimpan">
            <PesanGalat galat={galat} />
          </Alert>
        )}
        <Alert variant="info" title="Perlu persetujuan Keuangan lain">
          Catatan ini tidak memindahkan uang dan tidak mengubah invoice. Setelah disimpan, catatan menunggu persetujuan Keuangan lain.
        </Alert>
        <fieldset className="bo-fieldset">
          <legend className="rs-field__label">Kasus</legend>
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={idJenis}>
              Jenis kasus
            </label>
            <select
              id={idJenis}
              className="rs-field__input"
              value={jenis}
              aria-invalid={galatIsian.case_kind === undefined ? undefined : true}
              {...(galatIsian.case_kind === undefined ? {} : { "aria-describedby": `${idJenis}-galat` })}
              onChange={(e) => { setJenis(e.target.value as JenisKasus | ""); }}
            >
              <option value="">Pilih jenis kasus</option>
              {JENIS_KASUS.map((j) => (
                <option key={j.kode} value={j.kode}>
                  {j.label}
                </option>
              ))}
            </select>
            {galatIsian.case_kind === undefined ? null : (
              <p className="rs-field__error" id={`${idJenis}-galat`}>
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatIsian.case_kind}</span>
              </p>
            )}
          </div>
          <div className="bo-grid-2">
            <TextField
              label="Nomor invoice (opsional)"
              value={invoice}
              maxLength={40}
              readOnly={awal.kasus !== null}
              onChange={(e) => { setInvoice(e.target.value); }}
              hint={awal.kasus === null ? "Kosongkan untuk dana tanpa invoice." : "Dari kasus antrean."}
              {...(galatIsian.invoice_number === undefined ? {} : { error: galatIsian.invoice_number })}
            />
            <TextField
              label="Nominal (Rp)"
              inputMode="numeric"
              value={nominal}
              onChange={(e) => { setNominal(e.target.value); }}
              hint="Nominal yang diselesaikan, Rupiah bulat."
              {...(galatIsian.amount_idr === undefined ? {} : { error: galatIsian.amount_idr })}
            />
          </div>
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={idPihak}>
              Pihak terkait
            </label>
            <select
              id={idPihak}
              className="rs-field__input"
              value={pihak}
              aria-invalid={galatIsian.counterparty_kind === undefined ? undefined : true}
              {...(galatIsian.counterparty_kind === undefined ? {} : { "aria-describedby": `${idPihak}-galat` })}
              onChange={(e) => { setPihak(e.target.value as PihakTerkait | ""); }}
            >
              <option value="">Pilih pihak terkait</option>
              {PIHAK_TERKAIT.map((p) => (
                <option key={p.kode} value={p.kode}>
                  {p.label}
                </option>
              ))}
            </select>
            {galatIsian.counterparty_kind === undefined ? null : (
              <p className="rs-field__error" id={`${idPihak}-galat`}>
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatIsian.counterparty_kind}</span>
              </p>
            )}
          </div>
        </fieldset>
        <fieldset className="bo-fieldset">
          <legend className="rs-field__label">Penyelesaian</legend>
          <IsianTeks
            label="Ringkasan penyelesaian"
            nilai={ringkasan}
            bantu="Apa yang disepakati dan dilakukan di luar aplikasi. Disimpan terenkripsi."
            galat={galatIsian.summary}
            onUbah={setRingkasan}
          />
          <IsianBukti label="Bukti penyelesaian" galat={galatIsian.bukti} berkas={bukti} onPilih={setBukti} />
        </fieldset>
        <div className="bo-tombol-baris">
          <Link className="rs-btn rs-btn--secondary" href="/penyelesaian-kasus" prefetch={false}>
            Batal
          </Link>
          <Button type="submit" loading={sibuk} loadingLabel="Menyimpan...">
            Simpan dan kirim untuk persetujuan
          </Button>
        </div>
      </form>
    </Halaman>
  );
}
