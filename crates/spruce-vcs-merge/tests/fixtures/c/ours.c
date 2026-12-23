#include <stdio.h>

struct cart {
    int n;
    int ours;
};

enum color { RED };

typedef unsigned int ours_id;

typedef struct {
    int x;
    int ours;
} point;

int total(int a);
int ours_total(int a);

int total(int a)
{
    return a;
}

int ours_total(int a)
{
    return a + 1;
}

static void end(void) {}
