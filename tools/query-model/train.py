#!/usr/bin/env python3
"""Trains the tiny query-understanding model used by Volta's quick search (model v2).

A per-word tagger in two stages. Stage 1 labels every word of a query from the word itself,
its character n-grams and its neighbours. Stage 2 sees those labels too (the neighbours'
and a summary of what the whole query contains), so "new" in "new order" and in "new
albums" can resolve differently. Rust assembles the final labels into a plan
(crates/logic/src/query_model.rs).

All training data is generated here from lexicon.py (six languages) plus the real queries in
labeled.txt, so the app ships no phrase lists; it ships only the learned weights.

    python3 train.py            # trains, evaluates, writes ../../crates/logic/assets/
"""
import json, os, random, struct, sys, time
import numpy as np
import lexicon as L

NB = 1 << 14
TAGS = ["O", "F", "KS", "KA", "KR", "OL", "OS", "OP", "ON", "OO", "NUM", "BEFORE", "AFTER", "SINCE", "UNTIL",
        "FAV", "UNP", "QNUM", "MORE", "LESS", "UMIN", "USEC", "UHR", "RTHIS", "RLAST"] + [f"DEC{y}" for y in range(1920, 2030, 10)]
T = {n: i for i, n in enumerate(TAGS)}
C = len(TAGS)
NOW_YEAR = 2026            # relative years in tests; the app uses the real current year
YMIN, YMAX = 0, 9999

# ----------------------------------------------------------------------------- features

def tokenize(s):
    out, cur = [], []
    def flush():
        if not cur: return
        t = "".join(cur).rstrip("'")
        if t.startswith("'") and not (len(t) > 1 and t[1].isdigit()):
            t = t.lstrip("'")
        if t: out.append(t)
        cur.clear()
    for ch in s.lower():
        if ch.isalnum() or ch in "'’":
            cur.append("'" if ch == "’" else ch)
        else:
            flush()
    flush()
    return out

def fnv(s):
    h = 0x811C9DC5
    for b in s.encode("utf-8"):
        h = ((h ^ b) * 0x01000193) & 0xFFFFFFFF
    return h

def shape(t):
    if t.isdigit(): return f"d{len(t)}"
    r = t.lstrip("'")
    if r.endswith("'s"): r = r[:-2]
    elif r.endswith("s"): r = r[:-1]
    if r.isdigit() and r != t.lstrip("'"): return f"d{len(r)}s"
    if t.startswith("'") and r.isdigit(): return f"q{len(r)}"
    return "a"

def feature_strings(toks, i):
    t = toks[i]
    g = lambda k: toks[k] if 0 <= k < len(toks) else ("<s>" if k < 0 else "</s>")
    p1, p2, n1, n2 = g(i - 1), g(i - 2), g(i + 1), g(i + 2)
    f = ["b", "w:" + t, "p:" + p1, "n:" + n1, "pp:" + p2, "nn:" + n2,
         "pw:" + p1 + "|" + t, "wn:" + t + "|" + n1, "sh:" + shape(t),
         "psh:" + shape(p1) if p1[0] != "<" else "psh:<", "nsh:" + shape(n1) if n1[0] != "<" else "nsh:<"]
    f.append("pos:" + ("only" if len(toks) == 1 else "first" if i == 0 else "last" if i == len(toks) - 1 else "mid"))
    padded = "<" + t + ">"
    for n in (2, 3, 4, 5):
        for k in range(len(padded) - n + 1):
            f.append(f"c{n}:" + padded[k:k + n])
    return f

KIND_TAGS = {T["KS"], T["KA"], T["KR"]}
ORDER_TAGS = {T["OL"], T["OS"], T["OP"], T["ON"], T["OO"]}
YEAR_TAGS = {T["NUM"], T["RTHIS"], T["RLAST"]} | {T[f"DEC{y}"] for y in range(1920, 2030, 10)}
DUR_TAGS = {T["MORE"], T["LESS"], T["UMIN"], T["USEC"], T["UHR"]}

def stage2_strings(toks, i, tags):
    """Stage-1 labels of the neighbours, and a summary of the whole query."""
    g = lambda k: str(tags[k]) if 0 <= k < len(tags) else ("<s>" if k < 0 else "</s>")
    present = set(tags)
    flags = "".join("1" if present & s else "0" for s in (KIND_TAGS, ORDER_TAGS, YEAR_TAGS, DUR_TAGS, {T["QNUM"]}, {T["FAV"], T["UNP"]}))
    return ["s:" + g(i), "sp:" + g(i - 1), "sn:" + g(i + 1), "spp:" + g(i - 2), "snn:" + g(i + 2),
            "gf:" + flags, "gs:" + g(i) + "|" + flags, "gp:" + g(i - 1) + "|" + g(i) + "|" + g(i + 1)]

def hashed(strings):
    return [fnv(s) % NB for s in strings]

# ----------------------------------------------------------------------------- plan assembly

def parse_num(tok):
    q = tok.startswith("'")
    t = tok.lstrip("'")
    dec = False
    for suf in ("'s", "ern", "er", "s"):
        if t.endswith(suf) and t[:-len(suf)].isdigit():
            t, dec = t[:-len(suf)], True
            break
    if not t.isdigit(): return None
    n = int(t)
    if len(t) == 4 and 1900 <= n <= 2100:
        if dec: return (n, n + 9) if n % 10 == 0 else None
        return (n, n)
    if len(t) == 2 and n % 10 == 0:
        y = 1900 + n if n >= 30 else 2000 + n
        return (y, y + 9)
    if len(t) == 2 and q and not dec:
        y = 1900 + n if n >= 30 else 2000 + n
        return (y, y)
    return None

def parse_quantity(tok):
    """'5' -> (5, None); '5min' -> (5, 60)."""
    for suf, mult in (("min", 60), ("sec", 1), ("hr", 3600), ("h", 3600), ("m", 60), ("s", 1)):
        if tok.endswith(suf) and tok[:-len(suf)].isdigit() and len(tok) > len(suf):
            return int(tok[:-len(suf)]), mult
    if tok.isdigit() and len(tok) <= 5: return int(tok), None
    return None

def assemble(toks, tags, now=NOW_YEAR):
    kind = order = None
    fav = unp = False
    specs, text = [], []
    year_mod = dur_mod = None
    limit = dmin = dmax = None
    skip = False
    for i, (tok, tg) in enumerate(zip(toks, tags)):
        if skip:
            skip = False
            continue
        name = TAGS[tg]
        if name in ("KS", "KA", "KR") and kind is None: kind = {"KS": "songs", "KA": "albums", "KR": "artists"}[name]
        elif name in ("OL", "OS", "OP", "ON", "OO") and order is None:
            order = {"OL": "longest", "OS": "shortest", "OP": "mostplayed", "ON": "newest", "OO": "oldest"}[name]
        elif name == "FAV": fav = True
        elif name == "UNP": unp = True
        elif name in ("BEFORE", "AFTER", "SINCE", "UNTIL"): year_mod = name
        elif name in ("MORE", "LESS"): dur_mod = name
        elif name == "NUM":
            r = parse_num(tok)
            if r is None: text.append(tok)
            else: specs.append((r, year_mod)); year_mod = None
        elif name.startswith("DEC"):
            y = 1920 + 10 * (tg - T["DEC1920"]); specs.append(((y, y + 9), year_mod)); year_mod = None
        elif name in ("RTHIS", "RLAST"):
            if i == 0 or tags[i - 1] != tg:
                y = now if name == "RTHIS" else now - 1
                specs.append(((y, y), year_mod)); year_mod = None
        elif name == "QNUM":
            qn = parse_quantity(tok)
            if qn is None: text.append(tok); continue
            value, unit = qn
            if unit is None and i + 1 < len(tags) and TAGS[tags[i + 1]] in ("UMIN", "USEC", "UHR"):
                unit = {"UMIN": 60, "USEC": 1, "UHR": 3600}[TAGS[tags[i + 1]]]; skip = True
            if unit is not None:
                secs = value * unit
                if dur_mod == "MORE": dmin = secs
                elif dur_mod == "LESS": dmax = secs
                else: dmin, dmax = round(secs * 0.85, 1), round(secs * 1.15, 1)
                dur_mod = None
            else:
                limit = min(value, 500) if value > 0 else None
                dur_mod = None
        elif name == "O": text.append(tok)
    years = None
    if specs:
        if len(specs) >= 2 and specs[0][1] is None:
            years = (min(s[0][0] for s in specs), max(s[0][1] for s in specs))
        else:
            (lo, hi), m = specs[0]
            years = {None: (lo, hi), "BEFORE": (YMIN, lo - 1), "UNTIL": (YMIN, hi), "AFTER": (hi + 1, YMAX), "SINCE": (lo, YMAX)}[m]
    active = order is not None or years is not None or fav or unp or dmin is not None or dmax is not None
    joined = " ".join(text)
    if kind is None:
        if (fav or unp) and not text: kind = "songs"
        else: return None
    elif not active:
        return None
    return {"kind": kind, "order": order, "years": list(years) if years else None, "text": joined,
            "fav": fav, "unplayed": unp, "min_secs": dmin, "max_secs": dmax, "limit": limit}

# ----------------------------------------------------------------------------- data generation

def typo(w, rng):
    if len(w) < 4 or any(c.isdigit() for c in w): return w
    i = rng.randrange(1, len(w) - 1); k = rng.random()
    if k < 0.3: return w[:i] + w[i + 1:]
    if k < 0.55: return w[:i] + w[i + 1] + w[i] + w[i + 2:] if i + 2 <= len(w) else w
    if k < 0.8: return w[:i] + rng.choice("abcdefghijklmnopqrstuvwxyz") + w[i:]
    return w[:i] + rng.choice("abcdefghijklmnopqrstuvwxyz") + w[i + 1:]

class Gen:
    def __init__(self, rng, held=False, include_held=False):
        self.rng, self.held, self.include_held = rng, held, include_held
        self.langs = list(L.LANG_WEIGHTS)
        self.weights = [L.LANG_WEIGHTS[k] for k in self.langs]

    def lex(self):
        return L.LANGS[self.rng.choices(self.langs, self.weights)[0]]

    def pick(self, lex, key, tag):
        pool = lex[key]
        if lex is L.EN and key in L.HELD:
            held = [h.split() for h in L.HELD[key]]
            pool = held if self.held else (pool if self.include_held else [p for p in pool if p not in held])
        elif self.held:
            pool = lex[key]
        return [(w, T[tag]) for w in self.rng.choice(pool)]

    def name(self):
        r = self.rng.random()
        if r < 0.6: return [(w, T["O"]) for w in self.rng.choice(L.NAMES).split()]
        return [(w, T["O"]) for w in ["".join(self.rng.choice(L.SYL) for _ in range(self.rng.randint(1, 3))) for _ in range(self.rng.randint(1, 3))]]

    def year_phrase(self, lex):
        rng = self.rng
        def single():
            y = rng.randint(1955, 2025)
            if rng.random() < 0.1: return [("'" + str(y)[2:], T["NUM"])]
            return [(str(y), T["NUM"])]
        def decade():
            d = rng.choice(range(1920, 2030, 10))
            words = lex["DEC"].get(d)
            r = rng.random()
            if words and r < 0.4:
                return [(w, T[f"DEC{d}"]) for w in rng.choice(words)]
            if d < 1950 or r < 0.5: return [(f"{d}s", T["NUM"])]
            style = rng.choice([1, 2, 2, 3, 4, 5]) if d >= 1950 else 1
            if lex is L.DE and d >= 1950: style = rng.choice([4, 4, 6, 2, 1])
            if lex is not L.DE and style == 4: style = 2
            two = str(d)[2:]
            return [(f"{d}s" if style == 1 else f"{two}s" if style == 2 else f"{two}'s" if style == 3 else f"{two}er" if style == 4 else f"{two}ern" if style == 6 else two, T["NUM"])]
        k = rng.random()
        if k < 0.26: body = single()
        elif k < 0.50: body = decade()
        elif k < 0.62:
            rel = "RTHIS" if rng.random() < 0.5 else "RLAST"
            body = self.pick(lex, rel, rel)
        elif k < 0.76:
            a = rng.randint(1955, 2015); b = a + rng.randint(1, 12)
            sep = rng.choice([["to"], ["through"], ["-"], ["and"], ["until"], ["thru"]]) if lex is L.EN else rng.choice([["-"], ["and"], ["a"], ["bis"], ["à"], ["y"], ["e"]])
            body = [(str(a), T["NUM"])] + [(w, T["F"]) for w in sep if w != "-"] + [(str(b), T["NUM"])]
            if sep == ["and"] or rng.random() < 0.3: body = [("between" if lex is L.EN else "entre", T["F"])] + body
        else:
            m = rng.choice(["BEFORE", "AFTER", "SINCE", "UNTIL"])
            body = self.pick(lex, m, m) + (single() if rng.random() < 0.7 else decade())
        conn = [] if (body and body[0][1] in (T["BEFORE"], T["AFTER"], T["SINCE"], T["UNTIL"]) and rng.random() < 0.5) else [(w, T["F"]) for w in rng.choice(lex["CONN"])]
        if rng.random() < 0.3 and any(t == T["NUM"] or TAGS[t].startswith("DEC") for _, t in body): conn += [("the" if lex is L.EN else "", T["F"])] if lex is L.EN else []
        if rng.random() < 0.1 and len(body) <= 2 and lex["EARLY"]: conn += [(w, T["F"]) for w in rng.choice(lex["EARLY"])]
        return conn + body

    def duration_phrase(self, lex):
        rng = self.rng
        unit = rng.choice(["UMIN", "UMIN", "UMIN", "USEC", "UHR"])
        value = {"UMIN": rng.randint(1, 20), "USEC": rng.choice([15, 20, 30, 45, 60, 90, 120, 180]), "UHR": rng.randint(1, 3)}[unit]
        mod = self.pick(lex, rng.choice(["MORE", "LESS"]), "MORE") if False else None
        key = rng.choice(["MORE", "LESS"])
        mod = self.pick(lex, key, key)
        if rng.random() < 0.12 and unit == "UMIN": return mod + [(f"{value}min", T["QNUM"])]
        return mod + [(str(value), T["QNUM"])] + self.pick(lex, unit, unit)

    def positive(self):
        rng = self.rng
        lex = self.lex()
        post = rng.random() < lex["POST"]
        K = lambda: self.pick(lex, rng.choice(["KS", "KS", "KA", "KA", "KR"]), "KS") if False else None
        kk = rng.choices(["KS", "KA", "KR"], [0.45, 0.4, 0.15])[0]
        kind = self.pick(lex, kk, kk)
        feats = rng.sample(["order", "years", "fav", "unp", "dur", "limit", "text"], rng.choice([1, 1, 1, 1, 2, 2, 2, 3, 4]))
        if kk == "KR": feats = [f for f in feats if f not in ("dur", "unp")] or ["fav"]
        if "fav" in feats and "unp" in feats: feats.remove("unp")
        lead = [(w, T["F"]) for w in rng.choice(lex["LEAD"])]
        order = fav = unp = []
        if "order" in feats:
            ok = rng.choice(["OL", "OS", "OP", "ON", "OO"])
            order = self.pick(lex, ok, ok)
        if "fav" in feats: fav = self.pick(lex, "FAV", "FAV")
        if "unp" in feats: unp = self.pick(lex, "UNP", "UNP")
        years = self.year_phrase(lex) if "years" in feats else []
        dur = self.duration_phrase(lex) if "dur" in feats else []
        limit = [(str(rng.choice([3, 5, 10, 10, 20, 25, 50, 100])), T["QNUM"])] if "limit" in feats else []
        text_before = text_after = []
        if "text" in feats:
            if rng.random() < 0.25 and not post: text_before = self.name()
            else: text_after = [(w, T["F"]) for w in rng.choice(lex["BY"])] + self.name()
        trail = [(w, T["F"]) for w in rng.choice(lex["TRAIL"])] if rng.random() < 0.22 else []
        mods = fav or unp
        if not post:
            toks = lead + limit + text_before + mods + order + kind + text_after + years + dur
        else:
            toks = lead + limit + kind + mods + order + text_before + text_after + years + dur
        if limit and order and order[0][0] in ("top",) and not post and rng.random() < 0.6:
            toks = lead + order[:1] + limit + order[1:] + text_before + mods + kind + text_after + years + dur
        if years and rng.random() < 0.14:
            bare = [t for t in years if t[1] != T["F"]]
            toks = lead + limit + bare + mods + order + kind + text_before + text_after + dur
        if "years" in feats and "dur" in feats and rng.random() < 0.4:
            toks = [t for t in toks if t not in dur] + dur
        toks = [t for t in toks if t[0] != ""]
        return toks + trail

    def only_filter(self):
        """'my favorites' / 'never played': a filter with no kind word."""
        lex = self.lex()
        key = self.rng.choice(["FAV", "UNP"])
        lead = [(w, T["F"]) for w in self.rng.choice(lex["LEAD"])]
        return [t for t in lead + self.pick(lex, key, key) if t[0] != ""]

    def negative(self):
        rng = self.rng
        k = rng.random()
        if k < 0.7: return self.name()
        if k < 0.85: return self.name() + self.name()
        lex = self.lex()
        # command-looking words with no kind word: just a title
        key = rng.choice(["OL", "OS", "OP", "ON", "OO", "FAV", "UNP", "BEFORE", "AFTER", "MORE", "LESS"])
        return [(w, T["O"]) for w, _ in self.pick(lex, key, "O")] + self.name()

    def partial(self):
        rng = self.rng
        k = rng.random()
        if k < 0.35: return [(rng.choice(["1999", "2001", "1984", "1979", "2112", "1989", "2000"]), T["O"])]
        if k < 0.65: return self.name() + [(str(rng.randint(1, 200)), T["O"])]
        lex = self.lex()
        return [(w, T["O"]) for w, _ in self.year_phrase(lex)][:3] + self.name() if rng.random() < 0.5 else [(str(rng.randint(1, 30)), T["O"])] + [(w, T["O"]) for w, _ in self.pick(lex, "UMIN", "O")] + self.name()

def parse_labeled(path):
    out = []
    if not os.path.exists(path): return out
    for line in open(path, encoding="utf-8"):
        line = line.split("#")[0].strip()
        if not line: continue
        words, tags = [], []
        for item in line.split():
            w, _, tg = item.rpartition("/")
            if not w: w, tg = item, "O"
            if tg not in T: w, tg = item, "O"
            words.append(w); tags.append(T[tg])
        toks = tokenize(" ".join(words))
        if len(toks) == len(tags): out.append((line, toks, tags))
    return out

def finish(toks, rng, noise=True):
    words = [w for w, _ in toks]; tags = [t for _, t in toks]
    if not words: return None
    if noise: words = [typo(w, rng) if rng.random() < 0.09 else w for w in words]
    text = " ".join(words)
    if rng.random() < 0.15: text = text.upper() if rng.random() < 0.3 else text.title()
    new = tokenize(text)
    if len(new) != len(tags): return None
    return text, new, tags

def make(rng, n, held=False, include_held=False, noise=True):
    g = Gen(rng, held, include_held)
    out = []
    while len(out) < n:
        r = rng.random()
        toks = g.positive() if (r < 0.74 or held) else g.only_filter() if r < 0.77 else g.negative() if r < 0.90 else g.partial()
        s = finish(toks, rng, noise)
        if s: out.append(s)
    return out

# ----------------------------------------------------------------------------- training
# Everything here is sparse and parallel: features are hashed on every core, each batch is a
# sparse matrix product, and the independent models train at the same time.

import scipy.sparse as sp
from multiprocessing import get_context

WORKERS = int(os.environ.get("VQM_WORKERS", os.cpu_count() or 4))

def _rows(args):
    samples, tag_sets, mode = args
    idx, counts, labels = [], [], []
    for n, (_, toks, tags) in enumerate(samples):
        for i in range(len(toks)):
            f = hashed(feature_strings(toks, i) if mode == "base" else stage2_strings(toks, i, tag_sets[n]))
            idx.extend(f); counts.append(len(f)); labels.append(tags[i])
    return np.array(idx, np.int64), np.array(counts, np.int64), np.array(labels, np.int64)

def _pmap(fn, jobs):
    if len(jobs) == 1 or WORKERS == 1: return [fn(j) for j in jobs]
    with get_context("fork").Pool(min(WORKERS, len(jobs))) as pool:
        return pool.map(fn, jobs, chunksize=1)

def build_matrix(samples, tag_sets=None, mode="base"):
    """One row per word: its hashed features as a sparse 0/1 vector over NB buckets."""
    size = max(1, len(samples) // (WORKERS * 2))
    jobs = [(samples[k:k + size], None if tag_sets is None else tag_sets[k:k + size], mode) for k in range(0, len(samples), size)]
    parts = _pmap(_rows, jobs)
    idx = np.concatenate([p[0] for p in parts]); counts = np.concatenate([p[1] for p in parts]); y = np.concatenate([p[2] for p in parts])
    X = sp.csr_matrix((np.ones(len(idx), np.float32), idx, np.concatenate([[0], np.cumsum(counts)])), shape=(len(counts), NB))
    X.sum_duplicates()
    return X, y

def train(X, y, epochs=12, seed=0, tag=""):
    rng = np.random.default_rng(seed)
    n = X.shape[0]
    W = np.zeros((NB, C), np.float32); b = np.zeros(C, np.float32)
    mW, vW, mb, vb = np.zeros_like(W), np.zeros_like(W), np.zeros_like(b), np.zeros_like(b)
    lr, step = 0.03, 0
    t0 = time.time()
    for ep in range(epochs):
        order = rng.permutation(n); total = 0.0
        for s in range(0, n, 1024):
            batch = order[s:s + 1024]
            Xb = X[batch]
            z = np.asarray(Xb @ W) + b
            z -= z.max(1, keepdims=True); p = np.exp(z); p /= p.sum(1, keepdims=True)
            rows = np.arange(len(batch))
            total -= np.log(p[rows, y[batch]] + 1e-9).sum()
            p[rows, y[batch]] -= 1; p /= len(batch)
            gW = np.asarray(Xb.T @ p); gb = p.sum(0)
            step += 1
            for P, G, M, V in ((W, gW, mW, vW), (b, gb, mb, vb)):
                M *= 0.9; M += 0.1 * G; V *= 0.999; V += 0.001 * G * G
                P -= lr * (M / (1 - 0.9 ** step)) / (np.sqrt(V / (1 - 0.999 ** step)) + 1e-8)
            W *= 1 - 1e-6 * lr
        if ep == epochs - 1 or ep % 4 == 3:
            print(f"  {tag} epoch {ep + 1}/{epochs} loss {total / n:.4f} ({time.time() - t0:.0f}s)", flush=True)
        lr *= 0.80
    return W, b

def quantize(W, b):
    scale = np.maximum(np.abs(W).max(0), 1e-8) / 127.0
    return np.clip(np.round(W / scale), -127, 127).astype(np.int8), scale.astype(np.float32), b.astype(np.float32)

class Stage:
    def __init__(self, W, b):
        self.q, self.scale, self.b = quantize(W, b)
        self.qf = self.q.astype(np.float32)
    def scores(self, X): return np.asarray(X @ self.qf) * self.scale + self.b
    def predict(self, strings_per_token):
        out = []
        for s in strings_per_token:
            z = self.q[hashed(s)].astype(np.float32).sum(0) * self.scale + self.b
            out.append(int(z.argmax()))
        return out

def tag_query(s1, s2, toks):
    first = s1.predict([feature_strings(toks, i) for i in range(len(toks))])
    return s2.predict([feature_strings(toks, i) + stage2_strings(toks, i, first) for i in range(len(toks))])

def split_tags(samples, flat):
    out, k = [], 0
    for _, toks, _ in samples:
        out.append([int(v) for v in flat[k:k + len(toks)]]); k += len(toks)
    return out

def predict_two_stage(s1, s2, samples, base=None):
    X, y = base or build_matrix(samples)
    first = split_tags(samples, s1.scores(X).argmax(1))
    extra, _ = build_matrix(samples, first, "extra")
    return split_tags(samples, s2.scores(X + extra).argmax(1))

def _fit(job):
    kind, X, y, epochs, seed, tag = job
    return train(X, y, epochs, seed, tag)

def build(train_s, epochs, tag):
    """Stage 1 (two folds give honest predictions for stage 2, plus the full model), then stage 2.
    The three stage-1 models train at the same time."""
    t0 = time.time()
    X, y = build_matrix(train_s)
    print(f"  {tag} features ready ({time.time() - t0:.0f}s, {X.shape[0]} words)", flush=True)
    half = len(train_s) // 2
    cut = int(sum(len(t[1]) for t in train_s[:half]))
    A, B = np.arange(0, cut), np.arange(cut, X.shape[0])
    jobs = [("f0", X[B], y[B], epochs, 1, f"{tag} s1 fold0"), ("f1", X[A], y[A], epochs, 2, f"{tag} s1 fold1"), ("full", X, y, epochs, 7, f"{tag} s1 full")]
    with get_context("fork").Pool(3) as pool:
        (W0, b0), (W1, b1), (Wf, bf) = pool.map(_fit, jobs, chunksize=1)
    cross = split_tags(train_s[:half], Stage(W0, b0).scores(X[A]).argmax(1)) + split_tags(train_s[half:], Stage(W1, b1).scores(X[B]).argmax(1))
    rng = random.Random(3)
    noisy = []
    for tags_k in cross:
        t = list(tags_k)
        for i in range(len(t)):
            if rng.random() < 0.06: t[i] = rng.randrange(C)
        noisy.append(t)
    extra, _ = build_matrix(train_s, noisy, "extra")
    W2, b2 = train(X + extra, y, epochs=epochs, seed=8, tag=f"{tag} s2")
    print(f"  {tag} done in {time.time() - t0:.0f}s", flush=True)
    return Stage(Wf, bf), Stage(W2, b2)

# ----------------------------------------------------------------------------- evaluation

def evaluate(name, samples, s1, s2, show=5):
    tok_ok = tok_n = plan_ok = 0
    bad = []
    for (text, toks, tags), pred in zip(samples, predict_two_stage(s1, s2, samples)):
        tok_ok += sum(int(a == c) for a, c in zip(pred, tags)); tok_n += len(tags)
        want, got = assemble(toks, tags), assemble(toks, pred)
        if want == got: plan_ok += 1
        elif len(bad) < show: bad.append((text, want, got))
    print(f"{name}: tag accuracy {tok_ok / tok_n:.4f}, plan accuracy {plan_ok / len(samples):.4f} ({len(samples)} queries)")
    for text, want, got in bad: print("   miss:", repr(text), "\n      want", want, "\n      got ", got)
    return plan_ok / len(samples)

def _make(job):
    seed, n, held, include_held = job
    return make(random.Random(seed), n, held=held, include_held=include_held)

def make_parallel(seed, n, held=False, include_held=False):
    parts = _pmap(_make, [(seed * 1000 + k, n // WORKERS + 1, held, include_held) for k in range(WORKERS)])
    return [s for p in parts for s in p][:n]

def parse_spec(spec):
    if spec.strip() == "none": return None
    p = {"kind": None, "order": None, "years": None, "text": "", "fav": False, "unplayed": False, "min_secs": None, "max_secs": None, "limit": None}
    for part in spec.split():
        k, _, v = part.partition("=")
        if k == "kind": p["kind"] = v
        elif k == "order": p["order"] = v
        elif k == "years": a, b = v.split("-"); p["years"] = [int(a), int(b)]
        elif k == "text": p["text"] = v.replace("_", " ")
        elif k == "fav": p["fav"] = True
        elif k == "unp": p["unplayed"] = True
        elif k == "min": p["min_secs"] = float(v)
        elif k == "max": p["max_secs"] = float(v)
        elif k == "limit": p["limit"] = int(v)
    return p

def load_suite(path):
    cases = []
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if not line.strip() or line.startswith("#"): continue
        group, query, spec = line.split("\t")
        cases.append((group, query, parse_spec(spec)))
    return cases

def run_suite(cases, s1, s2):
    stats, misses = {}, []
    for group, query, want in cases:
        toks = tokenize(query)
        got = assemble(toks, tag_query(s1, s2, toks)) if toks else None
        ok = want == got
        a = stats.setdefault(group, [0, 0]); a[1] += 1; a[0] += ok
        if not ok: misses.append((group, query, want, got))
    return stats, misses

# ----------------------------------------------------------------------------- export

def export(s1, s2, root, golden):
    os.makedirs(root, exist_ok=True)
    with open(os.path.join(root, "query_model.bin"), "wb") as f:
        f.write(b"VQM2" + struct.pack("<II", NB, C))
        for s in (s1, s2):
            f.write(s.scale.tobytes()); f.write(s.b.tobytes()); f.write(s.q.tobytes())
    with open(os.path.join(root, "query_model_golden.json"), "w") as f:
        json.dump(golden, f, indent=1, ensure_ascii=False)
    return os.path.getsize(os.path.join(root, "query_model.bin"))

def measure(here, n_train, epochs, labeled, suite):
    """Held-out-word measurement model (runs beside the shipped model; only prints)."""
    test_s = make_parallel(99, 3000)
    held_s = make_parallel(5, 2500, held=True)
    train_s = make_parallel(7, n_train) + labeled * 20
    random.Random(1).shuffle(train_s)
    s1, s2 = build(train_s, epochs, "measure")
    print("== measurement model (held-out words excluded from training)")
    evaluate("held-out queries (seen vocabulary)", test_s, s1, s2)
    evaluate("held-out *words* never trained on", held_s, s1, s2, show=4)
    stats, _ = run_suite(suite, s1, s2)
    print("hand-written suite (measurement model):", {k: f"{a}/{b}" for k, (a, b) in stats.items()}, flush=True)

def main():
    here = os.path.dirname(os.path.abspath(__file__))
    n_train = int(os.environ.get("VQM_TRAIN", 60000)); epochs = int(os.environ.get("VQM_EPOCHS", 10))
    labeled = parse_labeled(os.path.join(here, "labeled.txt"))
    suite = load_suite(os.path.join(here, "suite.tsv"))
    t0 = time.time()
    child = get_context("fork").Process(target=measure, args=(here, n_train, epochs, labeled, suite))
    child.start()
    test_s = make_parallel(99, 3000)
    train_s = make_parallel(11, n_train, include_held=True) + labeled * 20
    random.Random(2).shuffle(train_s)
    s1, s2 = build(train_s, epochs, "ship")
    print("== shipped model (all vocabulary)")
    evaluate("shipped model, held-out queries", test_s, s1, s2)
    stats, misses = run_suite(suite, s1, s2)
    total = sum(b for a, b in stats.values()); ok = sum(a for a, b in stats.values())
    print(f"hand-written suite: {ok}/{total} = {ok / total:.3f}")
    for g, (a, b) in stats.items(): print(f"   {g:14} {a}/{b}")
    for g, q, want, got in misses: print(f"   MISS [{g}] {q!r}\n        want {want}\n        got  {got}")
    golden = []
    for g, q, want in suite:
        toks = tokenize(q); tags = tag_query(s1, s2, toks) if toks else []
        golden.append({"query": q, "tags": [TAGS[t] for t in tags], "plan": assemble(toks, tags) if toks else None})
    size = export(s1, s2, os.path.abspath(os.path.join(here, "..", "..", "crates", "logic", "assets")), golden)
    child.join()
    print(f"wrote query_model.bin: {size} bytes; total {time.time() - t0:.0f}s")

if __name__ == "__main__":
    main()
