"""Phrase lists the *trainer* draws from to invent training queries.

These never ship in the app: the model learns from them, and the app only carries the
learned weights. Multi-word phrases are lists of words; every word gets the phrase's role.
Add words here (or add real queries to labeled.txt) and retrain to teach the model more.
"""

def P(*phrases):
    """'most played' -> ['most', 'played']; a bare word -> ['word']."""
    return [p.split() for p in phrases]

EN = dict(
    KS=P("song", "songs", "track", "tracks", "tune", "tunes", "single", "singles", "music", "jam", "jams", "banger", "bangers", "numbers", "hit", "hits",
         "cut", "cuts", "anthem", "anthems", "ballad", "ballads", "melodies", "audio", "titles", "bop", "bops", "recordings", "compositions", "pieces"),
    KA=P("album", "albums", "record", "records", "lp", "lps", "release", "releases", "ep", "eps", "discs", "project", "projects", "compilation", "compilations",
         "mixtape", "mixtapes", "soundtrack", "soundtracks", "debut", "debuts", "full length", "collections", "studio albums"),
    KR=P("artist", "artists", "band", "bands", "singer", "singers", "musician", "musicians", "group", "groups", "act", "acts", "performer", "performers", "rapper", "rappers"),
    OL=P("longest", "lengthiest", "longest running", "really long", "most lengthy", "longer", "extra long", "epic length", "lengthy", "long", "drawn out", "never ending",
         "longest lasting", "most drawn out", "extended", "biggest runtime", "longest duration", "marathon", "lengthier", "runs longest"),
    OS=P("shortest", "briefest", "quickest", "really short", "most brief", "tiniest", "short", "quick", "brief", "snappy", "smallest", "bite sized", "shortest duration",
         "least long", "speediest", "shorter"),
    OP=P("most played", "top", "most listened", "most listened to", "most streamed", "most popular", "popular", "most replayed", "on repeat", "frequently played",
         "most heard", "heavy rotation", "top played", "best", "hottest", "most spun", "most loved", "overplayed", "played the most", "most played ever", "biggest",
         "most played lately", "go to"),
    ON=P("newest", "latest", "most recent", "recent", "recently added", "freshest", "newly added", "newly released", "brand new", "just added", "new", "fresh", "just released",
         "recently released", "most recently added", "most recently released", "latest added", "hot off the press", "current", "newer"),
    OO=P("oldest", "earliest", "old", "ancient", "most vintage", "first", "vintage", "old school", "dusty", "most ancient", "first ever", "earliest released", "older"),
    FAV=P("favorite", "favorites", "favourite", "favourites", "starred", "liked", "loved", "hearted", "my favorite", "my favourites", "that i love", "i liked", "i starred", "saved"),
    UNP=P("unplayed", "never played", "not played", "havent played", "haven't played", "unheard", "never heard", "not yet played", "never listened to", "havent listened to", "i havent heard"),
    MORE=P("over", "above", "longer than", "more than", "at least", "greater than", "exceeding", "over a", "no shorter than"),
    LESS=P("under", "below", "shorter than", "less than", "at most", "within", "no longer than", "not over"),
    UMIN=P("minute", "minutes", "min", "mins", "minutes long"),
    USEC=P("second", "seconds", "sec", "secs"),
    UHR=P("hour", "hours", "hr", "hrs"),
    RTHIS=P("this year", "this year's", "in this year"),
    RLAST=P("last year", "previous year", "last years"),
    LEAD=P("", "", "", "show me", "play", "find", "give me", "i want", "my", "the", "all the", "what are the", "list of", "whats the", "any", "some", "please",
           "can you show me", "i wanna hear", "pull up", "search", "look up", "get me", "i need", "let me see"),
    CONN=P("from", "in", "of", "during", "released in", "made in", "out in", "back in", "around", "circa", "from the year", "that came out in", "dating from", "from around", ""),
    BEFORE=P("before", "prior to", "earlier than", "pre", "older than", "not after"),
    AFTER=P("after", "later than", "post", "newer than"),
    SINCE=P("since", "starting in", "starting from", "from", "beginning in"),
    UNTIL=P("until", "till", "up to", "through", "thru", "no later than"),
    TRAIL=P("ever", "please", "pls", "in my library", "i have", "i own", "in my collection", "of all time", "right now", "available", "now", "ive got", "on here", "thx",
            "you have", "i listen to", "overall", "in total", "i've got", "in volta"),
    BY=P("by", "from", "of", "by the artist", "performed by"),
    DEC={1920: P("twenties"), 1930: P("thirties"), 1940: P("forties"), 1950: P("fifties"), 1960: P("sixties"), 1970: P("seventies"), 1980: P("eighties"),
         1990: P("nineties"), 2000: P("noughties", "aughts", "two thousands"), 2010: P("tens", "twenty tens"), 2020: P("twenty twenties")},
    EARLY=P("early", "late", "mid"),
    POST=0.15,
)

ES = dict(
    KS=P("canción", "canciones", "tema", "temas", "pista", "pistas", "música", "cancion", "sencillos", "éxitos"),
    KA=P("álbum", "álbumes", "albumes", "album", "albums", "disco", "discos", "lanzamientos"),
    KR=P("artista", "artistas", "grupo", "grupos", "banda", "bandas", "cantantes", "músicos"),
    OL=P("más largo", "más larga", "más largas", "más largos", "largo", "larga", "extensa", "más extensas"),
    OS=P("más corto", "más corta", "más cortas", "más cortos", "breve", "breves", "corto", "corta", "cortas"),
    OP=P("más escuchadas", "más escuchados", "más reproducidas", "más reproducidos", "más populares", "top", "más oídas", "más sonadas", "mejores"),
    ON=P("más recientes", "más reciente", "nuevos", "nuevas", "últimos", "últimas", "recién añadidas", "novedades", "recientes", "más nuevas", "más nuevos"),
    OO=P("más antiguos", "más antiguas", "más viejos", "más viejas", "primeros", "primeras", "antiguas", "antiguos"),
    FAV=P("favoritas", "favoritos", "favorita", "favorito", "guardadas", "con estrella", "que me gustan"),
    UNP=P("sin reproducir", "no escuchadas", "nunca escuchadas", "nunca reproducidas", "sin escuchar", "no reproducidas"),
    MORE=P("más de", "mayores de", "de más de", "superiores a", "al menos"),
    LESS=P("menos de", "menores de", "de menos de", "inferiores a", "máximo"),
    UMIN=P("minutos", "minuto", "min"), USEC=P("segundos", "segundo", "seg"), UHR=P("horas", "hora"),
    RTHIS=P("este año", "de este año"), RLAST=P("el año pasado", "año pasado"),
    LEAD=P("", "", "", "mis", "las", "los", "el", "la", "muéstrame", "ponme", "dame", "quiero", "todas", "todos", "busca", "pon", "enséñame"),
    CONN=P("de", "del", "en", "desde el año", "de los", "de la década de", "años", "de los años", ""),
    BEFORE=P("antes de", "anteriores a", "previos a", "antes del"), AFTER=P("después de", "posteriores a", "tras", "después del"),
    SINCE=P("desde", "a partir de", "desde el"), UNTIL=P("hasta", "hasta el"),
    TRAIL=P("por favor", "ahora", "en mi biblioteca", "que tengo", "ya", "en total", "de todos los tiempos", "gracias"),
    BY=P("de", "por", "del grupo"),
    DEC={1950: P("cincuenta"), 1960: P("sesenta"), 1970: P("setenta"), 1980: P("ochenta"), 1990: P("noventa"), 2000: P("dos mil")},
    EARLY=P("principios de", "finales de", "mediados de"), POST=0.85,
)

FR = dict(
    KS=P("chanson", "chansons", "titre", "titres", "morceau", "morceaux", "musique", "tubes", "pistes"),
    KA=P("album", "albums", "disque", "disques", "sorties", "compilations"),
    KR=P("artiste", "artistes", "groupe", "groupes", "chanteurs", "chanteuses"),
    OL=P("plus long", "plus longs", "plus longue", "plus longues", "long", "longue", "longs", "longues"),
    OS=P("plus court", "plus courts", "plus courte", "plus courtes", "court", "courte", "bref", "brefs"),
    OP=P("plus écoutés", "plus écoutées", "plus populaires", "plus joués", "plus jouées", "top", "meilleurs", "meilleures", "plus écouté"),
    ON=P("plus récents", "plus récentes", "plus récent", "nouveaux", "nouvelles", "derniers", "dernières", "récents", "récentes", "fraîchement ajoutés"),
    OO=P("plus anciens", "plus anciennes", "plus vieux", "plus vieilles", "premiers", "premières", "anciens", "anciennes"),
    FAV=P("favoris", "favorites", "favori", "favorite", "préférés", "préférées", "aimés", "aimées", "enregistrés"),
    UNP=P("jamais écoutés", "jamais écoutées", "non écoutés", "non écoutées", "pas écoutés", "jamais joués", "inécoutés"),
    MORE=P("plus de", "supérieurs à", "d'au moins", "au moins", "de plus de"), LESS=P("moins de", "inférieurs à", "de moins de", "au plus", "maximum"),
    UMIN=P("minutes", "minute", "min"), USEC=P("secondes", "seconde", "sec"), UHR=P("heures", "heure", "h"),
    RTHIS=P("cette année", "de cette année"), RLAST=P("l'année dernière", "année dernière", "l'an dernier"),
    LEAD=P("", "", "", "mes", "les", "le", "la", "montre moi", "mets", "donne moi", "je veux", "tous", "toutes", "cherche", "affiche"),
    CONN=P("de", "du", "des", "en", "dans", "années", "des années", "de l'année", ""),
    BEFORE=P("avant", "avant le", "antérieurs à", "avant l'an"), AFTER=P("après", "après le", "postérieurs à"),
    SINCE=P("depuis", "depuis le", "à partir de"), UNTIL=P("jusqu'en", "jusqu'à", "jusque"),
    TRAIL=P("s'il te plaît", "svp", "maintenant", "dans ma bibliothèque", "que j'ai", "au total", "de tous les temps", "merci"),
    BY=P("de", "par", "du groupe"), DEC={}, EARLY=P("début des", "fin des", "milieu des"), POST=0.85,
)

DE = dict(
    KS=P("lied", "lieder", "song", "songs", "titel", "stücke", "musik", "tracks", "hits", "lieder"),
    KA=P("album", "alben", "platte", "platten", "veröffentlichungen", "scheiben"),
    KR=P("künstler", "interpreten", "bands", "band", "sänger", "gruppen"),
    OL=P("längste", "längsten", "lange", "langes", "längstes"), OS=P("kürzeste", "kürzesten", "kurze", "kurzes", "kürzestes"),
    OP=P("meistgespielte", "meistgespielten", "beliebteste", "beliebtesten", "meistgehörte", "meistgehörten", "top", "beste", "besten", "häufigsten gespielten"),
    ON=P("neueste", "neuesten", "aktuellste", "neue", "neuen", "jüngste", "jüngsten", "frisch hinzugefügte"),
    OO=P("älteste", "ältesten", "früheste", "frühesten", "alte", "alten"),
    FAV=P("lieblings", "favoriten", "favorisierte", "markierte", "geliebte", "gespeicherte"),
    UNP=P("ungespielte", "nie gespielte", "noch nie gespielte", "ungehörte", "nie gehörte"),
    MORE=P("über", "länger als", "mehr als", "mindestens", "größer als"), LESS=P("unter", "kürzer als", "weniger als", "höchstens", "bis zu"),
    UMIN=P("minuten", "minute", "min"), USEC=P("sekunden", "sekunde", "sek"), UHR=P("stunden", "stunde", "std"),
    RTHIS=P("dieses jahr", "von diesem jahr", "dieses jahres"), RLAST=P("letztes jahr", "vom letzten jahr", "letzten jahres"),
    LEAD=P("", "", "", "meine", "die", "der", "das", "zeig mir", "spiel", "such", "gib mir", "ich will", "alle", "bitte", "finde"),
    CONN=P("aus", "von", "im", "in", "aus dem jahr", "der", "aus den", ""),
    BEFORE=P("vor", "vor dem", "früher als"), AFTER=P("nach", "nach dem", "später als"), SINCE=P("seit", "ab", "seit dem"), UNTIL=P("bis", "bis zum", "bis einschließlich"),
    TRAIL=P("bitte", "jetzt", "in meiner bibliothek", "die ich habe", "insgesamt", "aller zeiten", "danke"),
    BY=P("von", "vom", "der band"),
    DEC={1950: P("fünfziger"), 1960: P("sechziger"), 1970: P("siebziger"), 1980: P("achtziger"), 1990: P("neunziger")},
    EARLY=P("anfang der", "ende der", "mitte der"), POST=0.1,
)

PT = dict(
    KS=P("música", "músicas", "canção", "canções", "faixa", "faixas", "musica", "musicas", "sucessos", "temas"),
    KA=P("álbum", "álbuns", "album", "albuns", "disco", "discos", "lançamentos"),
    KR=P("artista", "artistas", "banda", "bandas", "cantores", "grupos"),
    OL=P("mais longa", "mais longas", "mais longo", "mais longos", "longa", "longo", "longas", "longos"),
    OS=P("mais curta", "mais curtas", "mais curto", "mais curtos", "curta", "curto", "breves", "breve"),
    OP=P("mais ouvidas", "mais ouvidos", "mais tocadas", "mais tocados", "populares", "top", "melhores", "mais reproduzidas"),
    ON=P("mais recentes", "mais recente", "novas", "novos", "últimas", "últimos", "recém adicionadas", "novidades", "recentes"),
    OO=P("mais antigas", "mais antigos", "mais velhas", "mais velhos", "primeiras", "primeiros", "antigas", "antigos"),
    FAV=P("favoritas", "favoritos", "favorita", "favorito", "curtidas", "curtidos", "salvas", "marcadas"),
    UNP=P("nunca ouvidas", "nunca ouvidos", "não ouvidas", "não ouvidos", "nunca tocadas", "sem ouvir", "não reproduzidas"),
    MORE=P("mais de", "acima de", "maiores que", "pelo menos", "superiores a"), LESS=P("menos de", "abaixo de", "menores que", "no máximo", "inferiores a"),
    UMIN=P("minutos", "minuto", "min"), USEC=P("segundos", "segundo", "seg"), UHR=P("horas", "hora"),
    RTHIS=P("deste ano", "esse ano", "este ano"), RLAST=P("do ano passado", "ano passado"),
    LEAD=P("", "", "", "minhas", "as", "os", "o", "a", "mostre", "toque", "me dê", "quero", "todas", "todos", "procure", "mostra"),
    CONN=P("de", "do", "da", "em", "dos anos", "desde o ano", "dos", ""),
    BEFORE=P("antes de", "anteriores a", "antes do"), AFTER=P("depois de", "posteriores a", "depois do"), SINCE=P("desde", "a partir de", "desde o"), UNTIL=P("até", "até o"),
    TRAIL=P("por favor", "agora", "na minha biblioteca", "que eu tenho", "no total", "de todos os tempos", "obrigado"),
    BY=P("de", "por", "da banda"),
    DEC={1950: P("cinquenta"), 1960: P("sessenta"), 1970: P("setenta"), 1980: P("oitenta"), 1990: P("noventa")},
    EARLY=P("começo dos", "final dos", "meados dos"), POST=0.85,
)

IT = dict(
    KS=P("canzone", "canzoni", "brano", "brani", "musica", "tracce", "traccia", "successi", "pezzi"),
    KA=P("album", "dischi", "disco", "uscite", "raccolte"),
    KR=P("artista", "artisti", "gruppo", "gruppi", "band", "cantanti"),
    OL=P("più lunga", "più lunghe", "più lungo", "più lunghi", "lunga", "lungo", "lunghe", "lunghi"),
    OS=P("più corta", "più corte", "più corto", "più corti", "più breve", "più brevi", "corta", "corto", "breve"),
    OP=P("più ascoltate", "più ascoltati", "più riprodotte", "più riprodotti", "popolari", "top", "migliori", "più suonate"),
    ON=P("più recenti", "più recente", "nuove", "nuovi", "ultime", "ultimi", "appena aggiunte", "novità", "recenti"),
    OO=P("più vecchie", "più vecchi", "più antichi", "più antiche", "prime", "primi", "vecchie", "vecchi"),
    FAV=P("preferite", "preferiti", "preferita", "preferito", "salvate", "con stella", "che amo"),
    UNP=P("mai ascoltate", "mai ascoltati", "non ascoltate", "non ascoltati", "mai riprodotte", "non riprodotte"),
    MORE=P("più di", "oltre", "superiori a", "almeno", "maggiori di"), LESS=P("meno di", "sotto", "inferiori a", "al massimo", "minori di"),
    UMIN=P("minuti", "minuto", "min"), USEC=P("secondi", "secondo", "sec"), UHR=P("ore", "ora"),
    RTHIS=P("di quest'anno", "quest'anno", "di questo anno"), RLAST=P("dell'anno scorso", "anno scorso", "l'anno scorso"),
    LEAD=P("", "", "", "le mie", "i miei", "le", "i", "il", "la", "mostrami", "metti", "dammi", "voglio", "tutte", "tutti", "cerca"),
    CONN=P("del", "dal", "degli", "di", "in", "anni", "degli anni", "dell'anno", ""),
    BEFORE=P("prima del", "prima di", "antecedenti al"), AFTER=P("dopo il", "dopo", "successivi al"), SINCE=P("da", "dal", "a partire dal"), UNTIL=P("fino al", "fino a", "entro il"),
    TRAIL=P("per favore", "ora", "nella mia libreria", "che ho", "in totale", "di sempre", "grazie"),
    BY=P("di", "dei", "del gruppo"),
    DEC={1950: P("cinquanta"), 1960: P("sessanta"), 1970: P("settanta"), 1980: P("ottanta"), 1990: P("novanta")},
    EARLY=P("inizio degli", "fine degli", "metà degli"), POST=0.85,
)

LANGS = {"en": EN, "es": ES, "fr": FR, "de": DE, "pt": PT, "it": IT}
LANG_WEIGHTS = {"en": 0.55, "es": 0.09, "fr": 0.09, "de": 0.09, "pt": 0.09, "it": 0.09}

# Words kept out of training while measuring how well the model generalises (English only).
HELD = {
    "KS": ["tunes", "numbers", "melodies"], "KA": ["discs", "projects", "collections"], "KR": ["performers", "acts"],
    "OL": ["lengthiest", "epic length", "lengthier"], "OS": ["tiniest", "most brief", "speediest"],
    "OP": ["heavy rotation", "most heard", "most spun"], "ON": ["freshest", "just added", "newer"], "OO": ["most vintage", "ancient", "older"],
    "FAV": ["hearted", "that i love"], "UNP": ["unheard", "never heard"], "MORE": ["exceeding"], "LESS": ["no longer than"],
}

# Names the trainer mixes in as the "thing being searched for": all labelled as plain text.
NAMES = ["beatles", "radiohead", "pink floyd", "taylor swift", "kendrick lamar", "daft punk", "the weeknd", "adele", "queen", "nirvana", "bjork", "miles davis", "bob dylan",
         "fleetwood mac", "arctic monkeys", "frank ocean", "tame impala", "the strokes", "led zeppelin", "david bowie", "lana del rey", "billie eilish", "drake", "kanye west",
         "bon iver", "mitski", "the cure", "joy division", "burial", "aphex twin", "sade", "prince", "stevie wonder", "amy winehouse", "gorillaz", "muse", "coldplay", "u2", "abba",
         "blink 182", "the 1975", "21 savage", "50 cent", "2pac", "sum 41", "ac dc", "mambo no 5", "1999", "7 rings", "99 problems", "twenty one pilots", "maroon 5", "jay z",
         "the longest johns", "new order", "old town road", "first aid kit", "the new pornographers", "latest recording", "best coast", "top gun", "heavy metal", "short stack",
         "blue", "midnight rain", "paper planes", "golden hour", "after dark", "before the storm", "since u been gone", "until the end", "hotel california", "bohemian rhapsody",
         "ocean eyes", "dreams", "yesterday", "closer", "royals", "starboy", "halo", "levitating", "the fate of ophelia", "digital love", "windowlicker", "teardrop", "angel",
         "karma police", "5 seconds of summer", "10 minutes", "last christmas", "this is america", "last resort", "last year", "this year", "two door cinema club", "3 doors down",
         "30 seconds to mars", "the 20 20 experience", "98 degrees", "112", "10cc", "50 first dates", "hour of the wolf", "minutes to midnight", "second hand news", "over the rainbow",
         "under pressure", "below the surface", "above and beyond", "more than a feeling", "less than zero", "at least", "within temptation", "favorite worst nightmare",
         "liked", "loved", "saved by the bell", "starred up", "los lobos", "rosalia", "bad bunny", "shakira", "daft punk", "stromae", "aya nakamura", "rammstein", "kraftwerk",
         "caetano veloso", "tom jobim", "laura pausini", "eros ramazzotti", "manu chao", "buena vista social club", "nena", "ludovico einaudi", "ennio morricone",
         "the best of me", "greatest hits", "most wanted", "first love", "new rules", "old money", "latest news", "recent history", "long way home", "short skirt long jacket"]
SYL = ["ka", "to", "mi", "ra", "ne", "lo", "su", "vi", "za", "ko", "ba", "de", "fi", "go", "hu", "ja", "ly", "mo", "na", "pe", "qui", "ro", "sa", "tu", "wo", "xe", "yu", "zen", "an", "el", "or", "ic", "ex"]
