// Exercise the example ELF over simulated USART0. Link this host test with libsimavr.
#include "avr_uart.h"
#include "sim_avr.h"
#include "sim_elf.h"
#include "sim_io.h"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

enum { HEADER = 14, PACKET = HEADER + 1 };
static uint8_t output[PACKET];
static unsigned received;

static void capture(avr_irq_t *irq, uint32_t value, void *arg) {
    (void)irq;
    (void)arg;
    if (received < sizeof output)
        output[received++] = (uint8_t)value;
}

static int expect(avr_t *cpu, const uint8_t *bytes, unsigned size) {
    while (received < size && cpu->cycle < 16000000) {
        int state = avr_run(cpu);
        if (state == cpu_Crashed || state == cpu_Done)
            return 0;
    }
    int ok = received == size && memcmp(bytes, output, size) == 0;
    received = 0;
    return ok;
}

static int exchange(avr_t *cpu) {
    avr_irq_t *rx = avr_io_getirq(cpu, AVR_IOCTL_UART_GETIRQ('0'), UART_IRQ_INPUT);
    avr_irq_t *tx = avr_io_getirq(cpu, AVR_IOCTL_UART_GETIRQ('0'), UART_IRQ_OUTPUT);
    if (!rx || !tx)
        return 0;
    uint32_t flags = 0;
    avr_ioctl(cpu, AVR_IOCTL_UART_SET_FLAGS('0'), &flags);
    avr_irq_register_notify(tx, capture, NULL);

    // Rejected values exceed the final peak and would expose any misdelivery.
    static const struct {
        uint8_t session, alias, generation, sample, peak;
    } cases[] = {
        {2, 7, 2, 21, 21}, {1, 7, 2, 99, 0}, {2, 8, 2, 98, 0},
        {2, 7, 1, 97, 0},  {2, 7, 2, 34, 34}, {2, 7, 2, 28, 34},
    };
    const uint8_t ready = '?';
    for (unsigned i = 0; i < sizeof cases / sizeof cases[0]; ++i) {
        if (!expect(cpu, &ready, 1))
            return 0;
        uint8_t frame[PACKET] = {
            1, 2, 1, cases[i].alias, cases[i].session, 0, 0, 0,
            cases[i].generation, 0, (uint8_t)(i + 1), 9, 8, 7, cases[i].sample,
        };
        for (unsigned j = 0; j < PACKET; ++j)
            avr_raise_irq(rx, frame[j]);

        frame[1] = cases[i].peak ? 3 : 5;
        frame[2] = cases[i].peak ? 1 : 0;
        frame[HEADER] = cases[i].peak;
        if (!expect(cpu, frame, HEADER + frame[2])) {
            fprintf(stderr, "unexpected device reply for sample %u\n", cases[i].sample);
            return 0;
        }
    }
    return expect(cpu, &ready, 1);
}

int main(int argc, char **argv) {
    elf_firmware_t firmware = {0};
    if (argc != 2 || elf_read_firmware(argv[1], &firmware) != 0)
        return 2;
    avr_t *cpu = avr_make_mcu_by_name("atmega328p");
    if (!cpu || avr_init(cpu) != 0)
        return 2;
    cpu->frequency = 16000000;
    avr_load_firmware(cpu, &firmware);
    int ok = exchange(cpu);
    avr_terminate(cpu);
    if (!ok)
        return 1;
    puts("Acton USART OK: 3 correlated replies, 3 stale or unknown routes rejected");
    return 0;
}
