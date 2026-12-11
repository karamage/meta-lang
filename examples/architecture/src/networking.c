#include "ae.c"
#include "connection.h"

int processClientRequests(int max_events) {
    return aeProcessEvents(max_events);
}
