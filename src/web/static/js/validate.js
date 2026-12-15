const OCTET = "(25[0-5]|2[0-4]\\d|1\\d\\d|[1-9]?\\d)";
const IPV4 = new RegExp(`^${OCTET}(\\.${OCTET}){3}$`);
const LABEL = "[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?";
const DOMAIN = new RegExp(`^${LABEL}(\\.${LABEL})*$`, "i");
const HOSTNAME = new RegExp(`^${LABEL}$`, "i");

export const isIpv4 = (value) => IPV4.test(value);

export const isIp = (value) => isIpv4(value) || (value.includes(":") && /^[0-9a-f:.]+$/i.test(value));

export const isDomain = (value) => value.length <= 253 && DOMAIN.test(value);

export const isHostname = (value) => HOSTNAME.test(value);

export const isMac = (value) => /^([0-9a-f]{2}[:-]){5}[0-9a-f]{2}$/i.test(value);

export function isNetwork(value) {
  const [ip, prefix, rest] = value.split("/");
  return rest === undefined && isIpv4(ip) && /^\d{1,2}$/.test(prefix ?? "") && Number(prefix) <= 32;
}

export function isServer(value) {
  const host = value.replace(/:\d{1,5}$/, "");
  return isIp(host) || isDomain(host);
}

/** `1.1.1.1`, `[v6]:port`, `udp://`, `tcp://`, `tls://host[:port]` or an `https://` URL. */
export function isUpstream(value) {
  if (value.startsWith("https://")) return isHttpsUrl(value);
  const [, scheme = "udp", rest] = value.match(/^(?:(udp|tcp|tls):\/\/)?(.+)$/) ?? [];
  const host = hostOf(rest ?? "");
  return scheme === "tls" ? isIp(host) || isDomain(host) : isIp(host);
}

function hostOf(text) {
  const bracketed = text.match(/^\[([^\]]+)\](?::\d{1,5})?$/);
  if (bracketed) return bracketed[1];
  return (text.match(/:/g) ?? []).length > 1 ? text : text.replace(/:\d{1,5}$/, "");
}

export const isPattern = (value) => isDomain(value.replace(/^\*\./, ""));

export const isRewriteAnswer = (value) => isIp(value) || isDomain(value);

export const isUrl = (value) => /^https?:\/\/[^\s/]+\S*$/i.test(value);

export function isSocketAddr(value) {
  const match = value.match(/^(?:(\d+\.\d+\.\d+\.\d+)|\[([0-9a-f:.]+)\]):(\d{1,5})$/i);
  return Boolean(match) && (match[1] ? isIpv4(match[1]) : isIp(match[2])) && Number(match[3]) <= 65535;
}

export function isHttpsUrl(value) {
  if (!value.startsWith("https://")) return false;
  try {
    return Boolean(new URL(value).hostname);
  } catch {
    return false;
  }
}
