#include <stdio.h>

struct cart {
    int n;
};

enum color { RED };

typedef struct {
    int x;
} point;

int total(int a);

int total(int a)
{
    return a;
}

static void end(void) {}
