#include <stdio.h>

struct cart {
    int n;
    int ours;
    const char *theirs;
};

enum color { RED };

typedef unsigned int ours_id;

union theirs_id { int i; char c; };

typedef struct {
    int x;
    int ours;
    int theirs[2];
} point;

int total(int a);
int ours_total(int a);
void theirs_total(int a);

int total(int a)
{
    return a;
}

int ours_total(int a)
{
    return a + 1;
}

void theirs_total(int a)
{
    total(a);
}

static void end(void) {}
