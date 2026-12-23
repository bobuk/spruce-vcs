#include <stdio.h>

struct cart {
    int n;
    const char *theirs;
};

enum color { RED };

union theirs_id { int i; char c; };

typedef struct {
    int x;
    int theirs[2];
} point;

int total(int a);
void theirs_total(int a);

int total(int a)
{
    return a;
}

void theirs_total(int a)
{
    total(a);
}

static void end(void) {}
