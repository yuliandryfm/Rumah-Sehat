"use client";

import { Alert, Badge, Button, RadioCard, RadioCardGroup, TextField } from "@rs/ui";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { buatKlienKeuanganRekanan, type Gagal, type IsianTarif, type KlienKeuanganRekanan, type TarifPembayaran } from "../../lib/keuangan-rekanan/klien.ts";
import {
  LABEL_JENIS_TARIF,
  LABEL_PEMBEBANAN,
  berlakuMulaiKeIso,
  bpKePersen,
  contohBiaya,
  kodeBankSah,
  kodeMetode,
  pembebananUntuk,
  persenKeBp,
  ringkasTarif,
  type JenisTarif,
  type KelompokMetode,
} from "../../lib/keuangan-rekanan/model.ts";
import { formatRupiah, uraiHarga } from "../../lib/katalog/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";

export interface BiayaPembayaranProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKeuanganRekanan;
}

/** Total invoice contoh untuk pratinjau biaya di formulir (ilustrasi hitungan, bukan angka bisnis). */
const CONTOH_INVOICE = 10_000_000;

const JENIS: readonly JenisTarif[] = ["none", "fixed", "percent", "fixed_plus_percent"];

const NAMA_BAWAAN: Readonly<Record<KelompokMetode, string>> = { va: "Virtual account", qris: "QRIS", kartu: "Kartu kredit" };

interface BarisMetode {
  readonly kode: string;
  readonly sekarang: TarifPembayaran | null;
  readonly nanti: readonly TarifPembayaran[];
}

/** Baris per metode: tarif berlaku sekarang (terbaru yang sudah berlaku) dan tarif mendatang. */
function kelompokkan(tarif: readonly TarifPembayaran[], kini: number): BarisMetode[] {
  const kode = [...new Set(tarif.map((t) => t.method_code))].sort();
  return kode.map((k) => {
    const milik = tarif.filter((t) => t.method_code === k);
    return {
      kode: k,
      sekarang: milik.find((t) => Date.parse(t.effective_from) <= kini) ?? null,
      nanti: milik.filter((t) => Date.parse(t.effective_from) > kini).reverse(),
    };
  });
}

/**
 * Biaya layanan pembayaran korporat (CR-057 Paket 1C, US-1927): tarif per metode berlaku-mulai, diatur Keuangan. Metode
 * tanpa tarif berlaku tidak ditawarkan ke HR (AC3). Biaya QRIS tidak dibebankan ke HR dan dipotong dari bagian klinik
 * (AC2, AC4); metode lain ditambahkan ke tagihan HR, nominal invoice tetap. Tanpa nilai awal (PT-36).
 */
export function BiayaPembayaran({ csrfToken, klien }: BiayaPembayaranProps) {
  const api = useMemo(() => klien ?? buatKlienKeuanganRekanan(csrfToken), [klien, csrfToken]);
  const [tarif, setTarif] = useState<readonly TarifPembayaran[] | null>(null);
  const [ppnBiayaKosong, setPpnBiayaKosong] = useState(false);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pesan, setPesan] = useState<string | null>(null);

  const muat = useCallback(async () => {
    const [h, pajak] = await Promise.all([api.tarifPembayaran(), api.pengaturanPajak()]);
    if (h.ok) {
      setTarif(h.data);
      setGalat(null);
    } else setGalat(h);
    if (pajak.ok) {
      const kini = Date.now();
      setPpnBiayaKosong(!pajak.data.fee_treatments.some((f) => f.fee_kind === "payment_fee" && Date.parse(f.effective_from) <= kini));
    }
  }, [api]);
  useEffect(() => {
    void muat();
  }, [muat]);

  const kini = Date.now();
  const baris = tarif === null ? [] : kelompokkan(tarif, kini);
  const adaBerlaku = baris.some((b) => b.sekarang !== null);

  return (
    <Halaman
      judul="Biaya layanan pembayaran"
      remah={<span>Keuangan</span>}
      bantu="Tarif per metode untuk pembayaran invoice korporat. Biaya metode selain QRIS ditambahkan ke tagihan HR; biaya QRIS tidak dibebankan ke HR dan dipotong dari bagian klinik. Pembayaran yang sudah dibuat tetap memakai tarif saat itu."
    >
      {pesan === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {pesan}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Tarif gagal dimuat">
          {galat.status === 403 ? "Menu ini hanya untuk sub-peran Keuangan." : galat.pesan}
        </Alert>
      )}
      {tarif === null ? null : (
        <>
          {adaBerlaku ? null : (
            <Alert variant="warning" title="Belum ada tarif berlaku">
              HR belum dapat memilih metode pembayaran. Metode tanpa tarif berlaku tidak ditawarkan.
            </Alert>
          )}
          {ppnBiayaKosong ? (
            <Alert variant="warning" title="Perlakuan PPN biaya layanan pembayaran belum diisi">
              Metode selain QRIS tidak ditawarkan sampai perlakuan PPN biaya layanan pembayaran diisi di <a href="/pengaturan-pajak">Pengaturan pajak</a>.
            </Alert>
          ) : null}
          <section className="bo-bagian" aria-labelledby="judul-tarif-metode">
            <h2 id="judul-tarif-metode">Tarif per metode</h2>
            {baris.length === 0 ? (
              <p className="bo-sub">Belum ada tarif yang diisi.</p>
            ) : (
              <div className="bo-tabel-bungkus">
                <table className="bo-tabel">
                  <caption className="bo-sr">Tarif biaya layanan pembayaran per metode</caption>
                  <thead>
                    <tr>
                      <th scope="col">Metode</th>
                      <th scope="col">Ditanggung</th>
                      <th scope="col">Berlaku sekarang</th>
                      <th scope="col">Mendatang</th>
                    </tr>
                  </thead>
                  <tbody>
                    {baris.map((b) => {
                      const acuan = b.sekarang ?? b.nanti[0] ?? null;
                      return (
                        <tr key={b.kode}>
                          <th scope="row">
                            {acuan?.display_name ?? b.kode}
                            <span className="bo-sub">{b.kode}</span>
                          </th>
                          <td>{acuan === null ? "-" : <Badge tone={LABEL_PEMBEBANAN[acuan.charged_to].tone}>{LABEL_PEMBEBANAN[acuan.charged_to].label}</Badge>}</td>
                          <td>
                            {b.sekarang === null ? (
                              <Badge tone="warning">Belum berlaku</Badge>
                            ) : (
                              <>
                                <strong className="bo-angka">{ringkasTarif(b.sekarang)}</strong>
                                <span className="bo-sub">sejak {formatWib(b.sekarang.effective_from)}</span>
                              </>
                            )}
                          </td>
                          <td>
                            {b.nanti.length === 0
                              ? "-"
                              : b.nanti.map((t) => (
                                  <span key={t.payment_method_fee_id} className="bo-sub">
                                    <span className="bo-angka">{ringkasTarif(t)}</span> mulai {formatWib(t.effective_from)}
                                  </span>
                                ))}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </section>
          <section className="bo-bagian" aria-labelledby="judul-simpan-tarif">
            <h2 id="judul-simpan-tarif">Simpan tarif</h2>
            <p className="bo-bantu">Tarif baru untuk metode yang sudah ada menggantikan tarif lama mulai waktu berlakunya. Isi sesuai tarif yang disepakati dengan DOKU.</p>
            <FormTarif
              simpan={(isi, b) => api.simpanTarifPembayaran(isi, b)}
              onSelesai={(t) => {
                setPesan(t);
                void muat();
              }}
            />
          </section>
        </>
      )}
    </Halaman>
  );
}

type GalatIsian = Partial<Record<"bank" | "display_name" | "fixed_idr" | "percent_bp" | "effective_from", string>>;

function FormTarif({
  simpan,
  onSelesai,
}: {
  readonly simpan: (isi: IsianTarif, berlakuMulai: string | null) => ReturnType<KlienKeuanganRekanan["simpanTarifPembayaran"]>;
  readonly onSelesai: (t: string) => void;
}) {
  const idJenis = useId();
  const [kelompok, setKelompok] = useState<KelompokMetode>("va");
  const [bank, setBank] = useState("");
  const [nama, setNama] = useState("");
  const [namaDiubah, setNamaDiubah] = useState(false);
  const [jenis, setJenis] = useState<JenisTarif>("fixed");
  const [tetap, setTetap] = useState("");
  const [persen, setPersen] = useState("");
  const [mulai, setMulai] = useState("");
  const [gi, setGi] = useState<GalatIsian>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const pakaiTetap = jenis === "fixed" || jenis === "fixed_plus_percent";
  const pakaiPersen = jenis === "percent" || jenis === "fixed_plus_percent";
  const pembebanan = pembebananUntuk(kelompok);
  const namaBawaan = kelompok === "va" && bank.trim() !== "" ? `${NAMA_BAWAAN.va} ${bank.trim().toUpperCase()}` : NAMA_BAWAAN[kelompok];
  const namaTampil = namaDiubah ? nama : namaBawaan;

  const nilaiTetap = pakaiTetap ? uraiHarga(tetap) : null;
  const nilaiBp = pakaiPersen ? persenKeBp(persen) : undefined;
  const pratinjauSah = (!pakaiTetap || nilaiTetap !== null) && (!pakaiPersen || nilaiBp !== undefined);
  const biayaContoh = pratinjauSah ? contohBiaya({ fee_type: jenis, fixed_idr: nilaiTetap, percent_bp: nilaiBp ?? null }, CONTOH_INVOICE) : null;

  const kirim = async () => {
    const g: GalatIsian = {};
    if (kelompok === "va" && !kodeBankSah(bank)) g.bank = "Isi kode bank sesuai DOKU, misalnya BCA atau BANK_MANDIRI.";
    if (namaTampil.trim() === "") g.display_name = "Isi nama metode yang tampil ke HR.";
    if (pakaiTetap && nilaiTetap === null) g.fixed_idr = "Isi biaya tetap dalam rupiah tanpa desimal.";
    if (pakaiPersen && nilaiBp === undefined) g.percent_bp = "Isi persentase 0 sampai 100, paling banyak dua desimal, misalnya 0,7.";
    const iso = berlakuMulaiKeIso(mulai);
    if (iso === undefined) g.effective_from = "Tanggal mulai berlaku tidak valid.";
    setGi(g);
    if (Object.keys(g).length > 0 || iso === undefined) return;
    setSibuk(true);
    const h = await simpan(
      {
        method_code: kodeMetode(kelompok, bank),
        display_name: namaTampil.trim(),
        fee_type: jenis,
        ...(pakaiTetap && nilaiTetap !== null ? { fixed_idr: nilaiTetap } : {}),
        ...(pakaiPersen && nilaiBp !== undefined ? { percent_bp: nilaiBp } : {}),
        charged_to: pembebanan,
      },
      iso,
    );
    setSibuk(false);
    if (!h.ok) {
      const dari = (f: string) => h.isian.find((e) => e.field === f)?.message;
      const gs: GalatIsian = {};
      const isi = (k: keyof GalatIsian, f: string) => {
        const m = dari(f);
        if (m !== undefined) gs[k] = m;
      };
      isi("bank", "method_code");
      isi("display_name", "display_name");
      isi("fixed_idr", "fixed_idr");
      isi("percent_bp", "percent_bp");
      isi("effective_from", "effective_from");
      setGi(gs);
      setGalat(h);
      return;
    }
    setGalat(null);
    setTetap("");
    setPersen("");
    setMulai("");
    onSelesai(`Tarif ${namaTampil.trim()} tersimpan.`);
  };

  return (
    <form
      className="bo-form bo-form-sempit"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        void kirim();
      }}
    >
      {galat === null ? null : (
        <Alert variant="danger" title="Tarif belum tersimpan">
          {galat.isian.find((e) => e.field === "charged_to")?.message ?? galat.pesan}
        </Alert>
      )}
      <RadioCardGroup legend="Metode" className="bo-metode-pilih">
        <RadioCard name="kelompok-metode" title="Virtual account" description="Per bank; biaya ditambahkan ke tagihan HR" checked={kelompok === "va"} onChange={() => { setKelompok("va"); }} />
        <RadioCard name="kelompok-metode" title="QRIS" description="HR tidak dikenai biaya; dipotong dari bagian klinik" checked={kelompok === "qris"} onChange={() => { setKelompok("qris"); }} />
        <RadioCard name="kelompok-metode" title="Kartu kredit" description="Biaya ditambahkan ke tagihan HR" checked={kelompok === "kartu"} onChange={() => { setKelompok("kartu"); }} />
      </RadioCardGroup>
      <div className="bo-grid-2">
        {kelompok === "va" ? (
          <TextField
            label="Kode bank di DOKU"
            value={bank}
            onChange={(e) => { setBank(e.target.value); }}
            hint={`Kode metode: ${kodeMetode("va", bank === "" ? "<KODE>" : bank)}`}
            autoComplete="off"
            {...(gi.bank === undefined ? {} : { error: gi.bank })}
          />
        ) : null}
        <TextField
          label="Nama metode untuk HR"
          value={namaTampil}
          maxLength={100}
          onChange={(e) => {
            setNama(e.target.value);
            setNamaDiubah(true);
          }}
          {...(gi.display_name === undefined ? {} : { error: gi.display_name })}
        />
      </div>
      <div className="bo-grid-2">
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idJenis}>
            Jenis tarif
          </label>
          <select id={idJenis} className="rs-field__input" value={jenis} onChange={(e) => { setJenis(JENIS.find((j) => j === e.target.value) ?? "none"); }}>
            {JENIS.map((j) => (
              <option key={j} value={j}>
                {LABEL_JENIS_TARIF[j]}
              </option>
            ))}
          </select>
        </div>
        <div className="bo-grid-2">
          {pakaiTetap ? (
            <TextField
              label="Biaya tetap (Rp)"
              inputMode="numeric"
              value={tetap}
              onChange={(e) => { setTetap(e.target.value); }}
              {...(gi.fixed_idr === undefined ? {} : { error: gi.fixed_idr })}
            />
          ) : null}
          {pakaiPersen ? (
            <TextField
              label="Persentase (%)"
              inputMode="decimal"
              value={persen}
              onChange={(e) => { setPersen(e.target.value); }}
              hint="Dari total invoice, misalnya 0,7"
              {...(gi.percent_bp === undefined ? {} : { error: gi.percent_bp })}
            />
          ) : null}
        </div>
      </div>
      <div className="bo-contoh-hitung" aria-live="polite">
        <p>
          <strong>Ditanggung:</strong> <Badge tone={LABEL_PEMBEBANAN[pembebanan].tone}>{LABEL_PEMBEBANAN[pembebanan].label}</Badge>
        </p>
        {biayaContoh === null ? (
          <p className="bo-sub">Isi tarif untuk melihat contoh perhitungan.</p>
        ) : pembebanan === "partner_share" ? (
          <p className="bo-sub">
            Contoh invoice {formatRupiah(CONTOH_INVOICE)}: HR membayar <span className="bo-angka">{formatRupiah(CONTOH_INVOICE)}</span>; bagian klinik dikurangi{" "}
            <span className="bo-angka">{formatRupiah(biayaContoh)}</span>.
          </p>
        ) : (
          <p className="bo-sub">
            Contoh invoice {formatRupiah(CONTOH_INVOICE)}: biaya {formatRupiah(biayaContoh)}, HR membayar{" "}
            <span className="bo-angka">{formatRupiah(CONTOH_INVOICE + biayaContoh)}</span>.
          </p>
        )}
        {pakaiPersen && nilaiBp !== undefined ? <p className="bo-sub">Tersimpan sebagai {bpKePersen(nilaiBp)} ({nilaiBp} basis poin).</p> : null}
      </div>
      <TextField
        label="Berlaku mulai (opsional)"
        type="datetime-local"
        value={mulai}
        onChange={(e) => { setMulai(e.target.value); }}
        hint="Kosongkan untuk berlaku segera. Tanggal lampau tidak diterima. Waktu dalam WIB."
        {...(gi.effective_from === undefined ? {} : { error: gi.effective_from })}
      />
      <div className="bo-tombol-baris">
        <Button type="submit" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan tarif
        </Button>
      </div>
    </form>
  );
}
