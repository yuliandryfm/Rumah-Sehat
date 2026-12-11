import type { Node } from "commonmark";

/** Teks polos sebuah node Markdown: hanya node teks dan kode; baris baru menjadi spasi, HTML mentah dibuang. */
export function teksPolos(node: Node): string {
  let s = "";
  const jalan = node.walker();
  for (let e = jalan.next(); e !== null; e = jalan.next()) {
    if (e.entering && (e.node.type === "text" || e.node.type === "code")) s += e.node.literal ?? "";
    if (e.entering && (e.node.type === "softbreak" || e.node.type === "linebreak")) s += " ";
  }
  return s;
}
