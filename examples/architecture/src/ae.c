#include <stdint.h>

int aeProcessEvents(int max_events) {
    // @meta-label reactor-dispatch
    if (max_events <= 0) {
        return 0;
    }
    return max_events;
}
