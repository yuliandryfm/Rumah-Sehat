"use client";

import { Alert, Badge, Button, Dialog, TextField } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState } from "react";
import { buatKlienParameterBisnis, type Gagal, type KlienParameterBisnis, type NilaiParameter, type ParameterBisnis as DataParameter } from "../../lib/parameter-bisnis/klien.ts";
import { KELOMPOK, LABEL_SATUAN, formatNilai, infoParameter, namaParameter, uraiNilai } from "../../lib/parameter-bisnis/model.ts";
import { berlakuMulaiKeIso } from "../../lib/keuangan-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { DialogAlasan } from "../cms/DialogAlasan.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface ParameterBisnisProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienParameterBisnis;
}

interface Batal {
  readonly param: DataParameter;
  readonly nilai: NilaiParameter;
}

/** Nilai beserta acuan waktunya, misalnya "24 jam sebelum jadwal". */
function teksNilai(p: DataParameter, nilai: number): string {
  const acuan = infoParameter(p.param_code).acuan;
  return acuan === undefined ? formatNilai(nilai, p.unit) : `${formatNilai(nilai, p.unit)} ${acuan}`;
}

/**
 * Parameter bisnis (US-812 AC1-AC3, PRD §3.7): batas waktu dan pengingat operasional berlaku-mulai, diatur Super Admin.
 * Nilai baru berlaku segera atau mulai tanggal yang dipilih; pesanan yang pembayarannya dibuat lebih dulu tetap memakai
 * nilai lama (AC2, AB-17). Perubahan terjadwal dapat dibatalkan sebelum berlaku. Satuan ditentukan sistem.
 */
export function ParameterBisnis({ csrfToken, klien }: ParameterBisnisProps) {
  const api = useMemo(() => klien ?? buatKlienParameterBisnis(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<readonly DataParameter[] | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pesan, setPesan] = useState<string | null>(null);
  const [ubah, setUbah] = useState<DataParameter | null>(null);
  const [batal, setBatal] = useState<Batal | null>(null);
  const [galatBatal, setGalatBatal] = useState<Gagal | null>(null);
  const [sibukBatal, setSibukBatal] = useState(false);

  const muat = useCallback(async () => {
    const h = await api.daftar();
    if (h.ok) {
      setData(h.data);
      setGalat(null);
    } else setGalat(h);
  }, [api]);
  useEffect(() => {
    void muat();
  }, [muat]);

  const batalkan = async (alasan: string) => {
    if (batal === null) return;
    setSibukBatal(true);
    const h = await api.batalkan(batal.nilai.business_parameter_id, alasan);
    setSibukBatal(false);
    if (!h.ok) {
      setGalatBatal(h);
      setBatal(null);
      void muat();
      return;
    }
    setGalatBatal(null);
    setPesan(`Perubahan ${namaParameter(batal.param.param_code, batal.param.scope_key)} mulai ${formatWib(batal.nilai.effective_from)} dibatalkan.`);
    setBatal(null);
    void muat();
  };

  const kosong = data?.filter((p) => p.current === null) ?? [];

  return (
    <Halaman
      judul="Parameter bisnis"
      remah={<span>Pengaturan</span>}
      bantu="Batas waktu dan pengingat operasional. Nilai baru berlaku segera atau mulai tanggal yang Anda pilih. Pesanan yang pembayarannya dibuat sebelum itu tetap memakai nilai lama."
    >
      {pesan === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {pesan}
        </Alert>
      )}
      {galatBatal === null ? null : (
        <Alert variant="danger" title="Perubahan belum dibatalkan">
          {galatBatal.isian[0]?.message ?? <PesanGalat galat={galatBatal} />}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Parameter gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {data === null ? null : (
        <>
          {kosong.length === 0 ? null : (
            <Alert variant="warning" title="Ada parameter tanpa nilai berlaku">
              Proses yang memakai parameter ini ditahan sampai nilainya diisi: {kosong.map((p) => namaParameter(p.param_code, p.scope_key)).join("; ")}.
            </Alert>
          )}
          {KELOMPOK.map((k) => {
            const baris = data.filter((p) => k.kode.includes(p.param_code));
            if (baris.length === 0) return null;
            return (
              <section key={k.id} className="bo-bagian" aria-labelledby={`judul-${k.id}`}>
                <h2 id={`judul-${k.id}`}>{k.judul}</h2>
                <div className="bo-tabel-bungkus">
                  <table className="bo-tabel bo-tabel--kartu bo-tabel--parameter">
                    <caption className="bo-sr">{k.judul}</caption>
                    <thead>
                      <tr>
                        <th scope="col">Parameter</th>
                        <th scope="col">Berlaku sekarang</th>
                        <th scope="col">Perubahan terjadwal</th>
                        <th scope="col">
                          <span className="bo-sr">Aksi</span>
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {baris.map((p) => {
                        const nama = namaParameter(p.param_code, p.scope_key);
                        const info = infoParameter(p.param_code);
                        return (
                          <tr key={`${p.param_code}/${p.scope_key}`}>
                            <th scope="row" className="bo-sel-nama">
                              {nama}
                              <span className="bo-sub">
                                {info.pb}
                                {info.catatan === undefined ? null : ` · ${info.catatan}`}
                              </span>
                            </th>
                            <td className="bo-sel-nilai">
                              {p.current === null ? (
                                <Badge tone="warning">Belum ada nilai berlaku</Badge>
                              ) : (
                                <>
                                  <strong className="bo-angka">{teksNilai(p, p.current.value)}</strong>
                                  <span className="bo-sub">sejak {formatWib(p.current.effective_from)}</span>
                                </>
                              )}
                            </td>
                            <td className={p.scheduled.length === 0 ? "bo-sel-jadwal bo-sel-kosong" : "bo-sel-jadwal"}>
                              {p.scheduled.length === 0
                                ? "-"
                                : p.scheduled.map((s) => (
                                    <span key={s.business_parameter_id} className="bo-sub">
                                      <span className="bo-angka">{formatNilai(s.value, p.unit)}</span> mulai {formatWib(s.effective_from)}{" "}
                                      <Button
                                        variant="text"
                                        aria-label={`Batalkan perubahan ${nama} mulai ${formatWib(s.effective_from)}`}
                                        onClick={() => {
                                          setPesan(null);
                                          setBatal({ param: p, nilai: s });
                                        }}
                                      >
                                        Batalkan
                                      </Button>
                                    </span>
                                  ))}
                            </td>
                            <td className="bo-sel-aksi">
                              <Button
                                variant="secondary"
                                aria-label={`Ubah ${nama}`}
                                onClick={() => {
                                  setPesan(null);
                                  setUbah(p);
                                }}
                              >
                                Ubah
                              </Button>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </section>
            );
          })}
        </>
      )}
      {ubah === null ? null : (
        <DialogUbah
          param={ubah}
          simpan={(nilai, b) => api.simpan(ubah.param_code, ubah.scope_key, nilai, b)}
          onTutup={() => {
            setUbah(null);
          }}
          onSelesai={(t) => {
            setUbah(null);
            setPesan(t);
            void muat();
          }}
        />
      )}
      {batal === null ? null : (
        <DialogAlasan
          judul={`Batalkan perubahan ${namaParameter(batal.param.param_code, batal.param.scope_key)}?`}
          penjelasan={`Nilai ${formatNilai(batal.nilai.value, batal.param.unit)} yang dijadwalkan mulai ${formatWib(batal.nilai.effective_from)} tidak akan berlaku. Nilai yang berlaku sekarang tetap dipakai.`}
          labelAksi="Batalkan perubahan"
          sibuk={sibukBatal}
          onBatal={() => {
            setBatal(null);
          }}
          onKirim={(alasan) => void batalkan(alasan)}
        />
      )}
    </Halaman>
  );
}

type GalatIsian = Partial<Record<"value" | "effective_from", string>>;

function DialogUbah({
  param,
  simpan,
  onTutup,
  onSelesai,
}: {
  readonly param: DataParameter;
  readonly simpan: (nilai: number, berlakuMulai: string | null) => ReturnType<KlienParameterBisnis["simpan"]>;
  readonly onTutup: () => void;
  readonly onSelesai: (t: string) => void;
}) {
  const nama = namaParameter(param.param_code, param.scope_key);
  const satuan = param.unit;
  const [nilai, setNilai] = useState("");
  const [mulai, setMulai] = useState("");
  const [gi, setGi] = useState<GalatIsian>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const kirim = async () => {
    const g: GalatIsian = {};
    const n = uraiNilai(nilai);
    if (n === undefined) g.value = `Isi angka bulat lebih dari nol dalam ${LABEL_SATUAN[satuan]}.`;
    const iso = berlakuMulaiKeIso(mulai);
    if (iso === undefined) g.effective_from = "Tanggal mulai berlaku tidak valid.";
    setGi(g);
    if (n === undefined || iso === undefined) return;
    setSibuk(true);
    const h = await simpan(n, iso);
    setSibuk(false);
    if (!h.ok) {
      const dari = (f: string) => h.isian.find((e) => e.field === f)?.message;
      const gs: GalatIsian = {};
      const v = dari("value");
      const e = dari("effective_from");
      if (v !== undefined) gs.value = v;
      if (e !== undefined) gs.effective_from = e;
      setGi(gs);
      setGalat(h);
      return;
    }
    onSelesai(
      iso === null
        ? `${nama} sekarang ${teksNilai(param, n)}.`
        : `${nama} menjadi ${teksNilai(param, n)} mulai ${formatWib(iso)}.`,
    );
  };

  return (
    <Dialog
      open
      title={`Ubah ${nama}`}
      description={
        param.current === null
          ? "Belum ada nilai berlaku untuk parameter ini."
          : `Berlaku sekarang: ${teksNilai(param, param.current.value)} (sejak ${formatWib(param.current.effective_from)}).`
      }
      onClose={onTutup}
      dismissible={!sibuk}
      actions={
        <>
          <Button variant="secondary" onClick={onTutup} disabled={sibuk}>
            Batal
          </Button>
          <Button loading={sibuk} loadingLabel="Menyimpan..." onClick={() => void kirim()}>
            Simpan nilai
          </Button>
        </>
      }
    >
      <form
        className="bo-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void kirim();
        }}
      >
        {galat === null ? null : (
          <Alert variant="danger" title="Nilai belum tersimpan">
            <PesanGalat galat={galat} />
          </Alert>
        )}
        <TextField
          label={`Nilai baru (${LABEL_SATUAN[satuan]})`}
          inputMode="numeric"
          autoComplete="off"
          value={nilai}
          onChange={(e) => {
            setNilai(e.target.value);
          }}
          hint="Angka bulat lebih dari nol. Satuan ditentukan sistem."
          {...(gi.value === undefined ? {} : { error: gi.value })}
        />
        <TextField
          label="Berlaku mulai (opsional)"
          type="datetime-local"
          value={mulai}
          onChange={(e) => {
            setMulai(e.target.value);
          }}
          hint="Kosongkan untuk berlaku segera. Tanggal lampau tidak diterima. Waktu dalam WIB."
          {...(gi.effective_from === undefined ? {} : { error: gi.effective_from })}
        />
      </form>
      {param.history.length === 0 && param.scheduled.length === 0 ? null : (
        <div className="bo-bagian">
          <h3>Riwayat nilai</h3>
          <ul className="bo-riwayat">
            {param.scheduled.map((s) => (
              <li key={s.business_parameter_id} className="bo-riwayat--tunggu">
                <span>
                  <span className="bo-angka">{formatNilai(s.value, satuan)}</span> mulai {formatWib(s.effective_from)} <Badge tone="info">Terjadwal</Badge>
                </span>
              </li>
            ))}
            {param.history.map((s) => (
              <li key={s.business_parameter_id}>
                <span>
                  <span className="bo-angka">{formatNilai(s.value, satuan)}</span> sejak {formatWib(s.effective_from)}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </Dialog>
  );
}
