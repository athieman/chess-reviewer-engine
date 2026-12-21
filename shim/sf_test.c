#include <stdio.h>
#include "sf_shim.h"

int main(int argc, char** argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    const char* net = argc > 1 ? argv[1] : "src";
    printf("TEST START net=%s\n", net);
    void* e = sf_create(net, 0, 0);
    printf("created=%p\n", e);
    if (!e) { printf("FAIL: engine creation\n"); return 1; }

    SFSearchResult r = sf_search(e, "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1", 300);
    printf("startpos: bestmove=%s score_cp=%d mate_in=%d depth=%d\n", r.bestmove, r.score_cp, r.mate_in, r.depth);

    SFSearchResult m = sf_search(e, "6k1/5ppp/8/8/8/8/8/R6K w - - 0 1", 300);
    printf("mate-in-1: bestmove=%s score_cp=%d mate_in=%d depth=%d\n", m.bestmove, m.score_cp, m.mate_in, m.depth);

    sf_destroy(e);
    int ok = r.bestmove[0] && m.bestmove[0] && m.mate_in == 1;
    printf(ok ? "PASS\n" : "FAIL\n");
    return ok ? 0 : 1;
}
